"""Convert RVM's split ONNX model (see split_refiner.py) to OpenVINO IR.

OpenVINO's ONNX frontend (2026.4 and later) reads every AveragePool with
ceil_mode=1 as AvgPool-16 with rounding CEIL_TORCH: ONNX, like PyTorch, drops
a last window that would start in the padding, and only CEIL_TORCH says so.
The NPU compiler runs AvgPool-16 as a software kernel on its SHAVE cores
rather than on the DPU, and RVM's three input poolings then make inference
about 4x slower (42 ms against 9 ms at 480x270).

Where it can't make a difference, this puts back the AvgPool-1 with CEIL
rounding that older OpenVINO made: no dilation, no padding at the end, and
strides no larger than the kernel, so that no window can start in padding.
Then it checks on the CPU that both models give the same outputs, over a few
frames of the recurrent state, before writing the IR.

usage: python convert_rvm.py IN.onnx OUT.xml
  (writes OUT.xml and OUT.bin)
"""
import sys

import numpy as np
import openvino as ov
import openvino.opset1 as ops1

# The daemon's input size (RVM_SIZE in model.rs) and recurrent states
# (RECURRENT): (name, channels, downscale factor).
WIDTH, HEIGHT = 480, 270
RECURRENT = [("r1", 16, 2), ("r2", 20, 4), ("r3", 40, 8), ("r4", 64, 16)]


def exact_as_avgpool1(attrs):
    """Whether AvgPool-16 with these attributes gives what AvgPool-1 with
    CEIL rounding does: CEIL keeps a last window starting in the padding
    that CEIL_TORCH drops, which needs padding at the end (or a stride
    longer than the kernel) to happen."""
    if attrs["rounding_type"].lower() != "ceil_torch":
        return False
    no_dilation = all(d == 1 for d in attrs["dilations"])
    no_end_pad = all(p == 0 for p in attrs["pads_end"])
    short_strides = all(s <= k for s, k in zip(attrs["strides"], attrs["kernel"]))
    return no_dilation and no_end_pad and short_strides and attrs["auto_pad"].lower() == "explicit"


def downgrade_avgpools(model):
    replaced = 0
    for op in model.get_ops():
        if op.get_type_name() != "AvgPool" or op.get_type_info().version_id != "opset16":
            continue
        attrs = op.get_attributes()
        if not exact_as_avgpool1(attrs):
            print(f"keeping {op.get_friendly_name()}: {attrs}")
            continue
        pool = ops1.avg_pool(
            op.input_value(0),
            strides=attrs["strides"],
            pads_begin=attrs["pads_begin"],
            pads_end=attrs["pads_end"],
            kernel_shape=attrs["kernel"],
            exclude_pad=attrs["exclude-pad"],
            rounding_type="ceil",
            auto_pad="explicit",
        )
        pool.set_friendly_name(op.get_friendly_name())
        op.output(0).replace(pool.output(0))
        replaced += 1
    model.validate_nodes_and_infer_types()
    return replaced


def outputs_match(original, converted, frames=3):
    """Run both models on the CPU in f32, at the daemon's size, carrying the
    recurrent state from frame to frame; return the largest difference."""
    shapes = {"src_sm": [1, 3, HEIGHT, WIDTH]}
    for name, channels, f in RECURRENT:
        shapes[name + "i"] = [1, channels, -(-HEIGHT // f), -(-WIDTH // f)]
    core = ov.Core()
    requests = []
    for model in (original, converted):
        model = model.clone()
        model.reshape(shapes)
        compiled = core.compile_model(model, "CPU", {"INFERENCE_PRECISION_HINT": "f32"})
        requests.append(compiled.create_infer_request())
    rng = np.random.default_rng(0)
    states = [{k: np.zeros(s, np.float16) for k, s in shapes.items() if k != "src_sm"} for _ in requests]
    worst = 0.0
    for _ in range(frames):
        src = rng.random(shapes["src_sm"]).astype(np.float16)
        results = []
        for request, state in zip(requests, states):
            out = {o.get_any_name(): v for o, v in request.infer({"src_sm": src, **state}).items()}
            for k in state:
                state[k] = out[k[:-1] + "o"]
            results.append(out)
        for k, a in results[0].items():
            diff = np.abs(a.astype(np.float32) - results[1][k].astype(np.float32)).max()
            worst = max(worst, float(diff))
    return worst


src, dst = sys.argv[1], sys.argv[2]
core = ov.Core()
original = core.read_model(src)
converted = core.read_model(src)
replaced = downgrade_avgpools(converted)
print(f"replaced {replaced} AvgPool-16 with AvgPool-1")
worst = outputs_match(original, converted)
if worst != 0.0:
    sys.exit(f"the converted model's outputs differ from the original's by up to {worst}")
ov.save_model(converted, dst, compress_to_fp16=False)
print(f"wrote {dst} (outputs identical to the ONNX model's)")
