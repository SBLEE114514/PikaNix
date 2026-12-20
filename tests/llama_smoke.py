"""Optional NixOS smoke test. Generate tiny, untrained GGUF weights locally.

The network maps the final colon in the prompt to the token sequence [2,1].
It tests the real completion runtime, not the quality of an instruction model.
"""

import json
import math
from pathlib import Path
import struct
import subprocess
import sys
import tempfile


def u32(value):
    return struct.pack("<I", value)


def u64(value):
    return struct.pack("<Q", value)


def string(value):
    data = value.encode()
    return u64(len(data)) + data


def array(kind, encode, values):
    return u32(9) + u32(kind) + u64(len(values)) + b"".join(map(encode, values))


def tiny_model():
    width = 32
    tokens = ["<unk>", "<s>", "</s>"]
    tokens += [f"<0x{i:02X}>" for i in range(256)]
    tokens += ["▁"] + [chr(i) for i in range(33, 127)]
    size = len(tokens)
    metadata = {
        "general.architecture": "llama",
        "general.name": "PikaNix ordering test",
        "llama.context_length": 4096,
        "llama.embedding_length": width,
        "llama.feed_forward_length": 64,
        "llama.block_count": 1,
        "llama.attention.head_count": 1,
        "llama.attention.head_count_kv": 1,
        "llama.rope.dimension_count": width,
        "llama.attention.layer_norm_rms_epsilon": u32(6) + struct.pack("<f", 1e-5),
        "tokenizer.ggml.model": "llama",
        "tokenizer.ggml.tokens": array(8, string, tokens),
        "tokenizer.ggml.scores": array(6, u32, [0] * size),
        "tokenizer.ggml.token_type": array(5, u32, [2, 3, 3] + [6] * 256 + [1] * (size - 259)),
        "tokenizer.ggml.bos_token_id": 1,
        "tokenizer.ggml.eos_token_id": 2,
        "tokenizer.ggml.unknown_token_id": 0,
    }
    shapes = {
        "token_embd": (width, size),
        "output_norm": (width,),
        "output": (width, size),
        "blk.0.attn_norm": (width,),
        "blk.0.ffn_norm": (width,),
        "blk.0.ffn_gate": (width, 64),
        "blk.0.ffn_up": (width, 64),
        "blk.0.ffn_down": (64, width),
    }
    for layer in ("attn_q", "attn_k", "attn_v", "attn_output"):
        shapes["blk.0." + layer] = (width, width)

    header = b"GGUF" + u32(3) + u64(len(shapes)) + u64(len(metadata))
    for key, value in metadata.items():
        if isinstance(value, str):
            value = u32(8) + string(value)
        elif isinstance(value, int):
            value = u32(4) + u32(value)
        header += string(key) + value

    # One-hot embeddings and a single transition per output token. The
    # attention and feed-forward layers are zero, leaving the residual.
    ids = [tokens.index(c) for c in ":[2,1]"] + [2]
    data = b""
    for name, shape in shapes.items():
        header += string(name + ".weight") + u32(len(shape))
        header += b"".join(map(u64, shape)) + u32(0) + u64(len(data))
        weights = [int(len(shape) == 1)] * math.prod(shape)
        if name == "token_embd":
            for token in range(size):
                weights[token * width] = 1
            for i, token in enumerate(ids):
                weights[token * width] = 0
                weights[token * width + i] = 1
        if name == "output":
            for i, token in enumerate(ids[1:]):
                weights[token * width + i] = 1
        data += struct.pack(f"<{len(weights)}f", *weights)
    return header + bytes(-len(header) % 32) + data


def check(root, cli):
    def run(*args, text=""):
        return subprocess.run(
            [cli, *args], input=text, text=True, stdout=subprocess.PIPE,
            check=True, timeout=145, env={"XDG_STATE_HOME": str(root)},
        ).stdout

    model = root / "fixture.gguf"
    model.write_bytes(tiny_model())
    draft = json.loads(run(
        "plan", "create", "--read-only", "--agent", "pika",
        "nixos.current-system@1", "nixos.system-generations@1",
    ))
    tasks = [str(step["task"]) for step in draft["steps"]]
    snapshot = root / "pikanix/tasks.json"
    original = snapshot.read_bytes()
    if json.loads(run("agent", "plan", *tasks)) != draft:
        raise RuntimeError("unable to recover read-only draft")
    draft["steps"].reverse()
    request = "compare generations first, then inspect the current system\n"
    actual = run("agent", "plan", *tasks, "--local-model", model, text=request)
    if json.loads(actual) != draft or snapshot.read_bytes() != original:
        raise RuntimeError("unexpected draft or task mutation")
    suggestion = run("agent", "ask", "--local-model", model, text=request)
    expected = ("pikanix plan create --read-only --agent pika "
                "nixos.system-generations@1 nixos.current-system@1")
    if expected not in suggestion.splitlines() or snapshot.read_bytes() != original:
        raise RuntimeError("unexpected suggestion or task mutation")
    print("Local GGUF suggested operations and reordered a draft without modifying tasks.")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory), Path(sys.argv[1]).absolute())
