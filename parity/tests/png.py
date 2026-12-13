"""Reads the app's pictures (8-bit RGB or RGBA PNGs, not interlaced) with nothing but the standard library."""
import struct, zlib


class Picture:
    def __init__(self, path):
        data = open(path, "rb").read()
        assert data[:8] == b"\x89PNG\r\n\x1a\n", f"{path} isn't a PNG"
        at, packed = 8, b""
        while at < len(data):
            length, kind = struct.unpack(">I4s", data[at:at + 8])
            body = data[at + 8:at + 8 + length]
            if kind == b"IHDR":
                self.width, self.height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", body)
                assert color in (2, 6) and depth in (8, 16) and not interlace, f"{path}: PNG type {color}, depth {depth}"
            elif kind == b"IDAT":
                packed += body
            at += 12 + length
        channels, size = {2: 3, 6: 4}[color], depth // 8
        step, stride = channels * size, self.width * channels * size
        raw, above, self.rows = zlib.decompress(packed), bytearray(stride), []
        for y in range(self.height):
            start = y * (stride + 1)
            filter_, line = raw[start], bytearray(raw[start + 1:start + 1 + stride])
            for i in range(stride) if filter_ else ():
                left = line[i - step] if i >= step else 0
                up, corner = above[i], above[i - step] if i >= step else 0
                if filter_ == 1:
                    add = left
                elif filter_ == 2:
                    add = up
                elif filter_ == 3:
                    add = (left + up) // 2
                else:
                    a, b, c = abs(up - corner), abs(left - corner), abs(left + up - 2 * corner)
                    add = left if a <= b and a <= c else up if b <= c else corner
                line[i] = (line[i] + add) & 255
            # The first byte of each channel is enough (the high byte, at 16 bits a channel).
            self.rows.append((line, step, size))
            above = line

    def pixel(self, x, y):
        """Red, green and blue at a pixel."""
        line, step, size = self.rows[int(y)]
        at = int(x) * step
        return line[at], line[at + size], line[at + 2 * size]

    def box(self, x, y, w, h):
        """The pixels of a rectangle, row by row."""
        return [[self.pixel(i, j) for i in range(max(0, int(x)), min(self.width, int(x + w)))]
                for j in range(max(0, int(y)), min(self.height, int(y + h)))]

    def brightness(self, step=7):
        """How bright the picture is, 0 to 255, from every `step`th pixel."""
        seen = [sum(self.pixel(x, y)) / 3 for y in range(0, self.height, step) for x in range(0, self.width, step)]
        return sum(seen) / len(seen)


def near(a, b, by=12):
    return all(abs(x - y) <= by for x, y in zip(a, b))
