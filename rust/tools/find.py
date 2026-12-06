"""在截图里按颜色找出矩形块, 输出中心坐标, 供自动化点击定位。"""
import sys
from PIL import Image

path = sys.argv[1]
im = Image.open(path).convert("RGB")
W, H = im.size
px = im.load()
targets = {
    "green": ((0x31, 0xC2, 0x7C), 22),
    "btnbg": ((0xF1, 0xF4, 0xF2), 4),
    "card": ((0xFF, 0xFF, 0xFF), 3),
}
name = sys.argv[2] if len(sys.argv) > 2 else "green"
tgt, tol = targets[name]

mask = [[False] * W for _ in range(H)]
for y in range(H):
    row = mask[y]
    for x in range(W):
        r, g, b = px[x, y]
        if abs(r - tgt[0]) <= tol and abs(g - tgt[1]) <= tol and abs(b - tgt[2]) <= tol:
            row[x] = True

seen = [[False] * W for _ in range(H)]
boxes = []
for y in range(H):
    for x in range(W):
        if not mask[y][x] or seen[y][x]:
            continue
        stack = [(x, y)]
        seen[y][x] = True
        x0 = x1 = x
        y0 = y1 = y
        n = 0
        while stack:
            cx, cy = stack.pop()
            n += 1
            x0, x1 = min(x0, cx), max(x1, cx)
            y0, y1 = min(y0, cy), max(y1, cy)
            for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)):
                nx, ny = cx + dx, cy + dy
                if 0 <= nx < W and 0 <= ny < H and mask[ny][nx] and not seen[ny][nx]:
                    seen[ny][nx] = True
                    stack.append((nx, ny))
        w, h = x1 - x0 + 1, y1 - y0 + 1
        if n >= 60 and w >= 12 and h >= 8:
            boxes.append((x0, y0, x1, y1, n))
boxes.sort(key=lambda b: (b[1], b[0]))
for x0, y0, x1, y1, n in boxes:
    print(f"rect=({x0},{y0})-({x1},{y1}) size={x1-x0+1}x{y1-y0+1} px={n} center=({(x0+x1)//2},{(y0+y1)//2})")
