// Processing-worker test hook. Count actual replies, never retain their pixels.
export const queue = {};

export function resetQueue() {
  Object.assign(queue, { decoded: 0, acknowledged: 0, maxPending: 0 });
}

export function trackReply(type, value) {
  if (type === "decode-gif") queue.decoded += value.frames.length;
  if (type === "gif-next") queue.decoded++;
  if (type === "encoder-add-frame") queue.acknowledged++;
  queue.maxPending = Math.max(queue.maxPending, queue.decoded - queue.acknowledged);
}
