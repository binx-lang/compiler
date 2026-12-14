def ints():
    m = {}; x = 1
    for i in range(1_000_000):
        x = (x * 1_103_515_245 + 12_345) % 2_147_483_648; m[x] = i
    hits = 0; y = 1
    for i in range(10_000_000):
        y = (y * 1_103_515_245 + 12_345) % 2_147_483_648
        hits += m.get(y, 0) if i % 2 == 0 else m.get(i, 1)
        hits %= 1_000_000_007
    z = 1
    for i in range(500_000):
        z = (z * 1_103_515_245 + 12_345) % 2_147_483_648; m.pop(z, None)
    return hits + len(m)
def strings():
    m = {f"key-{i}": i for i in range(200_000)}
    total = 0
    for r in range(5):
        for i in range(200_000): total += m.get(f"key-{i + r}", 0)
    return total + len(m)
print(ints()); print(strings())
