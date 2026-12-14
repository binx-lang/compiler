# The core of k-mer counting (see kmers.bx), in plain Python.
def main():
    n, k = 200_000_000, 8
    size = 4**k
    counts = [0] * size
    x, code = 42, 0
    for i in range(n):
        x = (x * 1103515245 + 12345) % 2147483648
        code = (code * 4 + x // 65536 % 4) % size
        if i >= k - 1:
            counts[code] += 1
    best = max(range(size), key=lambda i: (counts[i], -i))
    distinct = sum(1 for c in counts if c > 0)
    print(f"distinct {distinct}, most frequent {best} x {counts[best]}")

main()
