#!/usr/bin/env python3
"""Rewrites ArtCNN's mpv shaders so that Windows can prepare them quickly.

The originals share the pixels they read between the threads of a group. Microsoft's shader
compiler takes 4 to 28 seconds for each of their steps. Without sharing, each step takes a
fraction of a second, and calculates exactly the same.

Usage: artcnn.py <original.glsl> <rewritten.glsl>
"""
import re
import sys

text = open(sys.argv[1], encoding="utf-8").read()
license_text, *passes = re.split(r"(?m)^(?=//!DESC )", text)
out = [license_text + "// Changed for StinkerFin by tools/artcnn.py: threads read their pixels on their own.\n\n"]
for code in passes:
    shared = re.search(r"(?m)^shared (V4|F) inp\[.*\n", code)
    if shared:
        reads = dict(re.findall(r"(?m)^ +inp\[(\d+)\]\[y\]\[x\] = (.*);\n", code))
        scale = re.search(r"- offset\) \* (ivec2\(\d, \d\));", code).group(1)
        head, rest = code[: shared.start()], code[shared.end():]
        head = re.sub(r"(?m)^const ivec2 .*\n", "", head)
        body = rest[rest.index("    barrier();\n") + len("    barrier();\n"):]

        def read(m):
            kind, layer, x, y = m.groups()
            place = f"(ivec2(gl_GlobalInvocationID) + ivec2({int(x) - 1}, {int(y) - 1})) * {scale}"
            return f"    const {kind} inp_{layer}_{x}_{y} = {reads[layer].replace('input_base', place)};"

        body, n = re.subn(r"(?m)^    const (V4|F) inp_(\d+)_(\d)_(\d) = inp\[.*;$", read, body)
        assert n == 9 * len(reads) and "inp[" not in body
        code = head + "void hook() {\n" + body
    out.append(code)
open(sys.argv[2], "w", encoding="utf-8").write("".join(out))
