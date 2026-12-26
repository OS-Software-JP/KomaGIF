//! Private single-threaded ABI shared with web/index.ts. Input pointers always
//! come from Rust-owned allocations. No entry point takes a pointer from JS.

use std::{cell::RefCell, mem};

use crate::{
    Decoder, Dither, EncodeOptions, Encoder, Error, ErrorKind, Limits, LoopCount, Result,
    decode_still,
    encode::{Output, validate_still},
    encode_still,
    limits::filled,
};

const NONE: u32 = u32::MAX;
const STILL: u32 = u32::MAX - 1;

// One result mailbox per instance. JS consumes it, including any borrowed
// pixels, before making another call. All fields are little-endian u32s.
#[repr(C)]
#[derive(Default)]
pub(crate) struct Reply {
    error: u32,
    offset: u32,
    handle: u32,
    address: u32,
    length: u32,
    width: u32,
    height: u32,
    frames: u32,
    repeat: u32,
    duration_lo: u32,
    duration_hi: u32,
    zero_delays: u32,
    delay: u32,
}

impl Reply {
    fn buffer(bytes: &mut [u8]) -> Self {
        Self {
            address: bytes.as_mut_ptr() as u32,
            length: bytes.len() as u32,
            ..Self::default()
        }
    }

    fn failure(error: Error) -> Self {
        Self {
            error: match error.kind() {
                ErrorKind::InvalidArgument => 1,
                ErrorKind::InvalidData => 2,
                ErrorKind::UnexpectedEof => 3,
                ErrorKind::Unsupported => 4,
                ErrorKind::AnimatedInput => 5,
                ErrorKind::LimitExceeded => 6,
                ErrorKind::AllocationFailed => 7,
                ErrorKind::InvalidState => 8,
                ErrorKind::Io => 9,
            },
            offset: error.offset().map_or(NONE, |n| n as u32),
            ..Self::default()
        }
    }
}

#[derive(Default)]
enum Operation {
    Input(Limits),
    Decode(Decoder<'static>),
    Still(u16, u16, EncodeOptions),
    Encode(Encoder<Output>),
    #[default]
    Done,
}

struct Session {
    id: u32,
    op: Operation,
    // Compressed input, reusable RGBA transfer buffer, or finished output.
    bytes: Vec<u8>,
}

#[derive(Default)]
struct Registry {
    generation: u32,
    sessions: Vec<Session>,
    reply: Reply,
}

fn invalid_state() -> Error {
    Error::new(ErrorKind::InvalidState)
}

impl Registry {
    fn open(&mut self, op: Operation, bytes: Vec<u8>) -> Result<Reply> {
        // A fresh token on every allocation prevents stale handles from
        // referring to a different session even if the slot is reused.
        let id = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Error::new(ErrorKind::LimitExceeded))?;
        self.sessions
            .try_reserve(1)
            .map_err(|_| Error::new(ErrorKind::AllocationFailed))?;
        let mut session = Session { id, op, bytes };
        let mut reply = Reply::buffer(&mut session.bytes);
        reply.handle = id;
        if let Operation::Encode(encoder) = &session.op {
            reply.length = encoder.output_bytes();
        }
        self.sessions.push(session);
        self.generation = id;
        Ok(reply)
    }

    fn session(&mut self, id: u32) -> Result<&mut Session> {
        self.sessions
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or_else(invalid_state)
    }
}

thread_local! {
    static REGISTRY: RefCell<Registry> = RefCell::default();
}

fn run(command: impl FnOnce(&mut Registry) -> Result<Reply>) -> *const Reply {
    REGISTRY.with_borrow_mut(|registry| {
        registry.reply = command(registry).unwrap_or_else(Reply::failure);
        &raw const registry.reply
    })
}

// Zero denotes an omitted JS limit. The wrapper rejects explicit zeroes.
fn limit(value: u32, default: u32) -> u32 {
    if value == 0 { default } else { value }
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_abi() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_input(
    len: usize,
    input_bytes: u32,
    pixels: u32,
    frames: u32,
    working_bytes: u32,
) -> *const Reply {
    run(|registry| {
        let defaults = Limits::default();
        let limits = Limits {
            max_input_bytes: limit(input_bytes, defaults.max_input_bytes),
            max_pixels: limit(pixels, defaults.max_pixels),
            max_frames: limit(frames, defaults.max_frames),
            max_working_bytes: limit(working_bytes, defaults.max_working_bytes),
            ..defaults
        };
        limits.check_input(len)?;
        registry.open(Operation::Input(limits), filled(len, 0)?)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_decode(id: u32, still: u32) -> *const Reply {
    run(|registry| {
        let session = registry.session(id)?;
        let Operation::Input(limits) = session.op else {
            return Err(invalid_state());
        };
        let bytes = mem::take(&mut session.bytes);
        if still != 0 {
            let image = decode_still(&bytes, limits)?;
            session.op = Operation::Done;
            session.bytes = image.rgba;
            return Ok(Reply {
                width: image.width.into(),
                height: image.height.into(),
                ..Reply::buffer(&mut session.bytes)
            });
        }

        let decoder = Decoder::from_owned(bytes, limits)?;
        let info = decoder.info();
        session.op = Operation::Decode(decoder);
        Ok(Reply {
            width: info.width.into(),
            height: info.height.into(),
            frames: info.frame_count,
            repeat: info.loop_count.to_raw().map_or(NONE, u32::from),
            duration_lo: info.duration_cs as u32,
            duration_hi: (info.duration_cs >> 32) as u32,
            zero_delays: info.zero_delay_frames,
            ..Reply::default()
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_next(id: u32) -> *const Reply {
    run(|registry| {
        let Operation::Decode(decoder) = &mut registry.session(id)?.op else {
            return Err(invalid_state());
        };
        match decoder.next_frame()? {
            Some(frame) => Ok(Reply {
                address: frame.rgba.as_ptr() as u32,
                length: frame.rgba.len() as u32,
                delay: frame.delay_cs.into(),
                ..Reply::default()
            }),
            None => Ok(Reply::default()),
        }
    })
}

// Scalar arguments allow preflight checks without passing a JS-owned pointer.
// NONE for alpha or dither selects the same default as the Rust API.
#[unsafe(no_mangle)]
pub extern "C" fn kg_encoder(
    width: u16,
    height: u16,
    repeat: u32,
    alpha: u32,
    dither: u32,
    pixels: u32,
    frames: u32,
    working_bytes: u32,
    output_bytes: u32,
    still_len: usize,
) -> *const Reply {
    run(|registry| {
        let defaults = EncodeOptions::default();
        let limits = Limits {
            max_pixels: limit(pixels, defaults.limits.max_pixels),
            max_frames: limit(frames, defaults.limits.max_frames),
            max_working_bytes: limit(working_bytes, defaults.limits.max_working_bytes),
            max_output_bytes: limit(output_bytes, defaults.limits.max_output_bytes),
            ..defaults.limits
        };
        let options = EncodeOptions {
            alpha_threshold: if alpha == NONE {
                defaults.alpha_threshold
            } else {
                alpha as u8
            },
            dither: match dither {
                NONE => defaults.dither,
                0 => Dither::None,
                _ => Dither::FloydSteinberg,
            },
            limits,
        };

        if repeat == STILL {
            validate_still(width, height, still_len, options)?;
            return registry.open(
                Operation::Still(width, height, options),
                filled(still_len, 0)?,
            );
        }
        let count = LoopCount::from_raw((repeat != NONE).then_some(repeat as u16));
        let encoder = Encoder::buffered(width, height, count, options)?;
        registry.open(Operation::Encode(encoder), Vec::new())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_frame(id: u32, len: usize) -> *const Reply {
    run(|registry| {
        let session = registry.session(id)?;
        let Operation::Encode(encoder) = &session.op else {
            return Err(invalid_state());
        };
        encoder.validate_frame(len)?;
        if session.bytes.is_empty() {
            session.bytes = filled(len, 0)?;
        }
        Ok(Reply::buffer(&mut session.bytes))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_write(id: u32, delay: u16) -> *const Reply {
    run(|registry| {
        let session = registry.session(id)?;
        match &mut session.op {
            Operation::Still(width, height, options) => {
                session.bytes = encode_still(*width, *height, &session.bytes, *options)?;
                session.op = Operation::Done;
                Ok(Reply::buffer(&mut session.bytes))
            }
            Operation::Encode(encoder) => {
                encoder.write_frame(&session.bytes, delay)?;
                Ok(Reply {
                    length: encoder.output_bytes(),
                    ..Reply::default()
                })
            }
            _ => Err(invalid_state()),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_finish(id: u32) -> *const Reply {
    run(|registry| {
        let session = registry.session(id)?;
        let Operation::Encode(encoder) = mem::take(&mut session.op) else {
            return Err(invalid_state());
        };
        session.bytes = encoder.finish()?.into_vec();
        Ok(Reply::buffer(&mut session.bytes))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn kg_close(id: u32) {
    REGISTRY.with_borrow_mut(|registry| {
        if let Some(index) = registry.sessions.iter().position(|s| s.id == id) {
            registry.sessions.swap_remove(index);
        }
    });
}
