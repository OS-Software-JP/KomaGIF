// Side effect in the test processing worker only. No weights or remote API.
import { Tensor } from "@huggingface/transformers";
import { ModelSingleton } from "../src/lib/modelManager";

const manager = ModelSingleton.getInstance();
manager.loadModel = async () => {};
manager.getMainModel = () => ({
  id: "test/mask",
  processor: async image => ({ pixel_values: image }),
  model: Object.assign(async ({ input: { width, height, data } }) => {
    const mask = new Float32Array(width * height);
    for (let i = 0; i < mask.length; i++) {
      mask[i] = data[4 * i + 3] ? data[4 * i] / 255 : 0;
    }
    return { mask: new Tensor("float32", mask, [1, height, width]) };
  }, { sessions: { model: { inputNames: ["input"], outputNames: ["mask"] } } }),
});
