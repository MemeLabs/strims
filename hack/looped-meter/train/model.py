# Copyright 2026 Strims contributors
# SPDX-License-Identifier: AGPL-3.0-only
"""strims-looped's runner as a torch module, in float64, and its weights
file (strims-looped/1).

The forward pass is crates/strims-looped's (its crate docs define it):

    h0_t  = bias + sum_f x_tf E_f + sum_c T_c[v_tc]
    layer h <- h + concat_heads(softmax(Q K^T scale + mask) V) W_O
          h <- h + (W2 ReLU(W1 h + b1) + b2)
    R     = c + lin ceil(n / div) + log2 ceil(log2 n)   passes of the block
    out   = W_r h_final[0] + b_r

with every head of a layer reading the h the layer started from, a head's
mask none or causal (token i attends to j <= i), softmax as e^(s - m) over
the row's max m, the weighted values summed and divided by the weights'
sum, and ReLU(a) = a where a > 0, else 0 (NaN too). Nothing is
normalised.

Sums run in torch's order, not the runner's index order, and torch's exp
is not the runner's, so outputs agree with the runner's to rounding
(tests/test_parity.py measures it on the runner's own fixtures), not bit
for bit.

A batch holds sequences of different lengths padded to one: `lengths`
gives each one's n. A pad token is a key no query attends to (its score is
-inf, its weight exactly 0), so it changes no real token's result; pads'
own rows are computed and ignored. R follows each sequence's n: a sequence
whose R is below the batch's most keeps its hidden state past its R
passes.

    net = LoopedNet.from_weights(json.load(open("w.json")))
    out, hidden = net(numeric, categorical, lengths)
    json.dump(net.to_weights(meta), f, allow_nan=False)
"""

import math
from dataclasses import dataclass, field

import torch

FORMAT = "strims-looped/1"
# strims-looped's EXP_FLOPS: what its counting rule charges an exp.
EXP_FLOPS = 37


def default_scale(d_k):
    """A head's scale when its file gives none (strims-looped's
    default_scale): 1/sqrt(d_k)."""
    return 1.0 / math.sqrt(d_k)


@dataclass(frozen=True)
class Loops:
    c: int
    lin: int
    div: int
    log2: int

    def count(self, n):
        """R for n >= 1 tokens."""
        return self.c + self.lin * -(-n // self.div) + self.log2 * (n - 1).bit_length()


@dataclass(frozen=True)
class LayerArch:
    d_k: int
    d_hidden: int
    # One per head: "none" or "causal", and its scale.
    masks: tuple
    scales: tuple

    @property
    def heads(self):
        return len(self.masks)


@dataclass(frozen=True)
class Arch:
    """A net's shapes and constants: everything but its weights."""

    d: int
    numeric: int
    categorical: tuple
    out: int
    loops: Loops
    layers: tuple = field(default=())


def tensor(obj, shape, path):
    """A weights file's tensor as float64, its shape checked."""
    if list(obj.get("shape", [])) != list(shape):
        raise ValueError(f"{path}: shape {obj.get('shape')}, expected {list(shape)}")
    data = obj["data"]
    size = math.prod(shape)
    if len(data) != size:
        raise ValueError(f"{path}: {len(data)} values for shape {list(shape)}")
    t = torch.tensor([float(x) for x in data], dtype=torch.float64).reshape(shape)
    if not torch.isfinite(t).all():
        raise ValueError(f"{path}: a value is not finite")
    return t


def out_tensor(t):
    t = t.detach().to(torch.float64).contiguous()
    return {"shape": list(t.shape), "data": [float(x) for x in t.reshape(-1).tolist()]}


def arch_of(w):
    """The architecture of the weights file `w` (parsed JSON)."""
    if w.get("format") != FORMAT:
        raise ValueError(f"format {w.get('format')!r}, expected {FORMAT!r}")
    lp = w["loops"]
    loops = Loops(int(lp["c"]), int(lp["lin"]), int(lp["div"]), int(lp["log2"]))
    if loops.div < 1:
        raise ValueError("loops.div must be at least 1")
    layers = []
    for layer in w["layers"]:
        d_k = int(layer["d_k"])
        masks, scales = [], []
        for head in layer["heads"]:
            mask = head.get("mask", "none")
            if mask not in ("none", "causal"):
                raise ValueError(f"mask {mask!r}")
            masks.append(mask)
            scales.append(float(head["scale"]) if "scale" in head else default_scale(d_k))
        layers.append(LayerArch(d_k, int(layer["d_hidden"]), tuple(masks), tuple(scales)))
    return Arch(
        d=int(w["d"]),
        numeric=int(w["numeric"]),
        categorical=tuple(int(v) for v in w["categorical"]),
        out=int(w["out"]),
        loops=loops,
        layers=tuple(layers),
    )


def ceil_div(a, b):
    return -(-a // b)


def flops(arch, n):
    """The FLOPs a run of `arch` over n tokens spends, by strims-looped's
    counting rule (its crate docs' Cost; Net::flops): the embedding n·(2d·F
    + d·C); per pass, per head n·6·d·d_k for Q, K and V, (4·d_k + 4 +
    EXP_FLOPS) per attended pair (n², or n(n+1)/2 causal) and n·d_k, then
    n·(2·heads·d_k·d + d) for W_O where the layer has heads, and
    n·(d_hidden·(2d + 2) + d·(2·d_hidden + 2)) for the feed-forward; the
    readout out·(2d + 1)."""
    d = arch.d
    block = 0
    for la in arch.layers:
        if la.heads:
            for mask in la.masks:
                pairs = n * n if mask == "none" else n * (n + 1) // 2
                block += n * 6 * d * la.d_k + pairs * (4 * la.d_k + 4 + EXP_FLOPS) + n * la.d_k
            block += n * (2 * la.heads * la.d_k * d + d)
        block += n * (la.d_hidden * (2 * d + 2) + d * (2 * la.d_hidden + 2))
    embed = n * (2 * d * arch.numeric + d * len(arch.categorical))
    return embed + arch.loops.count(n) * block + arch.out * (2 * d + 1)


class LoopedNet(torch.nn.Module):
    """The runner's net as torch parameters (zeros until loaded or set):
    emb_bias [d], emb_numeric [F, d], tables[c] [values, d]; per layer
    q, k, v [heads, d, d_k], o [heads·d_k, d], w1 [d_hidden, d], b1
    [d_hidden], w2 [d, d_hidden], b2 [d]; readout_w [out, d], readout_b
    [out]. Heads' scales and masks are fixed (buffers)."""

    def __init__(self, arch):
        super().__init__()
        self.arch = arch
        f64 = torch.float64
        p = torch.nn.Parameter
        d = arch.d
        self.emb_bias = p(torch.zeros(d, dtype=f64))
        self.emb_numeric = p(torch.zeros(arch.numeric, d, dtype=f64))
        self.tables = torch.nn.ParameterList([p(torch.zeros(v, d, dtype=f64)) for v in arch.categorical])
        self.layers = torch.nn.ModuleList()
        for la in arch.layers:
            m = torch.nn.Module()
            h, dk, dh = la.heads, la.d_k, la.d_hidden
            m.q = p(torch.zeros(h, d, dk, dtype=f64))
            m.k = p(torch.zeros(h, d, dk, dtype=f64))
            m.v = p(torch.zeros(h, d, dk, dtype=f64))
            m.o = p(torch.zeros(h * dk, d, dtype=f64))
            m.w1 = p(torch.zeros(dh, d, dtype=f64))
            m.b1 = p(torch.zeros(dh, dtype=f64))
            m.w2 = p(torch.zeros(d, dh, dtype=f64))
            m.b2 = p(torch.zeros(d, dtype=f64))
            m.register_buffer("scale", torch.tensor(la.scales, dtype=f64).reshape(h))
            m.register_buffer("causal", torch.tensor([x == "causal" for x in la.masks], dtype=torch.bool).reshape(h))
            self.layers.append(m)
        self.readout_w = p(torch.zeros(arch.out, d, dtype=f64))
        self.readout_b = p(torch.zeros(arch.out, dtype=f64))

    # --- the weights file ---------------------------------------------

    @classmethod
    def from_weights(cls, w):
        """The net of the weights file `w` (parsed JSON), every value as
        the file gives it."""
        a = arch_of(w)
        net = cls(a)
        d = a.d
        e = w["embedding"]
        if len(e["tables"]) != len(a.categorical):
            raise ValueError(f"{len(e['tables'])} tables for {len(a.categorical)} categorical fields")
        with torch.no_grad():
            net.emb_bias.copy_(tensor(e["bias"], [d], "embedding.bias"))
            net.emb_numeric.copy_(tensor(e["numeric"], [a.numeric, d], "embedding.numeric"))
            for c, (t, v) in enumerate(zip(e["tables"], a.categorical)):
                net.tables[c].copy_(tensor(t, [v, d], f"embedding.tables[{c}]"))
            for i, (la, lw, m) in enumerate(zip(a.layers, w["layers"], net.layers)):
                p = f"layers[{i}]"
                for h, hw in enumerate(lw["heads"]):
                    for name in ("q", "k", "v"):
                        getattr(m, name)[h].copy_(tensor(hw[name], [d, la.d_k], f"{p}.heads[{h}].{name}"))
                m.o.copy_(tensor(lw["o"], [la.heads * la.d_k, d], f"{p}.o"))
                m.w1.copy_(tensor(lw["w1"], [la.d_hidden, d], f"{p}.w1"))
                m.b1.copy_(tensor(lw["b1"], [la.d_hidden], f"{p}.b1"))
                m.w2.copy_(tensor(lw["w2"], [d, la.d_hidden], f"{p}.w2"))
                m.b2.copy_(tensor(lw["b2"], [d], f"{p}.b2"))
            r = w["readout"]
            net.readout_w.copy_(tensor(r["w"], [a.out, d], "readout.w"))
            net.readout_b.copy_(tensor(r["b"], [a.out], "readout.b"))
        net.meta = w.get("meta")
        return net

    def to_weights(self, meta=None):
        """The net as a strims-looped/1 weights file (a dict for
        json.dump), with `meta` if given."""
        a = self.arch
        layers = []
        for la, m in zip(a.layers, self.layers):
            heads = [
                {
                    "mask": la.masks[h],
                    "scale": float(la.scales[h]),
                    "q": out_tensor(m.q[h]),
                    "k": out_tensor(m.k[h]),
                    "v": out_tensor(m.v[h]),
                }
                for h in range(la.heads)
            ]
            layers.append(
                {
                    "d_k": la.d_k,
                    "d_hidden": la.d_hidden,
                    "heads": heads,
                    "o": out_tensor(m.o),
                    "w1": out_tensor(m.w1),
                    "b1": out_tensor(m.b1),
                    "w2": out_tensor(m.w2),
                    "b2": out_tensor(m.b2),
                }
            )
        w = {
            "format": FORMAT,
            "d": a.d,
            "numeric": a.numeric,
            "categorical": list(a.categorical),
            "out": a.out,
            "loops": {"c": a.loops.c, "lin": a.loops.lin, "div": a.loops.div, "log2": a.loops.log2},
            "embedding": {
                "bias": out_tensor(self.emb_bias),
                "numeric": out_tensor(self.emb_numeric),
                "tables": [out_tensor(t) for t in self.tables],
            },
            "layers": layers,
            "readout": {"w": out_tensor(self.readout_w), "b": out_tensor(self.readout_b)},
        }
        for name, t in self.named_parameters():
            if not torch.isfinite(t).all():
                raise ValueError(f"{name} holds a value that is not finite")
        if meta is not None:
            w["meta"] = meta
        return w

    # --- the forward pass ---------------------------------------------

    def loops(self, lengths):
        """R for each sequence of `lengths` tokens, a long tensor."""
        return torch.tensor([self.arch.loops.count(int(n)) for n in lengths.tolist()], dtype=torch.long)

    def embed(self, numeric, categorical):
        h = self.emb_bias + numeric @ self.emb_numeric
        for c, t in enumerate(self.tables):
            h = h + t[categorical[..., c]]
        return h

    def attention(self, m, h, allowed):
        q = torch.einsum("btd,hdk->bhtk", h, m.q)
        k = torch.einsum("btd,hdk->bhtk", h, m.k)
        v = torch.einsum("btd,hdk->bhtk", h, m.v)
        s = (q @ k.transpose(-1, -2)) * m.scale[None, :, None, None]
        s = s.masked_fill(~allowed, -math.inf)
        mx = s.amax(dim=-1, keepdim=True)
        e = torch.exp(s - mx)
        heads = (e @ v) / e.sum(dim=-1, keepdim=True)
        b, n_heads, t, dk = heads.shape
        cat = heads.permute(0, 2, 1, 3).reshape(b, t, n_heads * dk)
        return h + cat @ m.o

    def feed_forward(self, m, h):
        a = h @ m.w1.T + m.b1
        u = torch.where(a > 0, a, torch.zeros((), dtype=a.dtype))
        return h + (u @ m.w2.T + m.b2)

    def block(self, h, allowed):
        for la, m, a in zip(self.arch.layers, self.layers, allowed):
            if la.heads:
                h = self.attention(m, h, a)
            h = self.feed_forward(m, h)
        return h

    def masks(self, lengths, t):
        """Per layer, [B, heads, T, T] (None for a layer without heads):
        which keys each query attends to, key j < n and, causal, j <= i."""
        j = torch.arange(t)
        key = j[None, :] < lengths[:, None]
        causal = j[None, :] <= j[:, None]
        out = []
        for la, m in zip(self.arch.layers, self.layers):
            if not la.heads:
                out.append(None)
                continue
            rule = torch.where(m.causal[:, None, None], causal[None], torch.ones_like(causal)[None])
            out.append(rule[None] & key[:, None, None, :])
        return out

    def forward(self, numeric, categorical, lengths):
        """numeric [B, T, F] float64, categorical [B, T, C] long, lengths
        [B] (each 1..T): (out [B, out], hidden [B, T, d]), hidden after
        each sequence's own R passes; rows past a sequence's n are pads'."""
        b, t = numeric.shape[0], numeric.shape[1]
        if (lengths < 1).any() or (lengths > t).any():
            raise ValueError("every length is 1..T")
        h = self.embed(numeric, categorical)
        rs = self.loops(lengths)
        if self.arch.layers:
            allowed = self.masks(lengths, t)
            top = int(rs.max())
            for p in range(top):
                nxt = self.block(h, allowed)
                if bool((rs > p).all()):
                    h = nxt
                else:
                    h = torch.where((rs > p)[:, None, None], nxt, h)
        out = h[:, 0] @ self.readout_w.T + self.readout_b
        return out, h
