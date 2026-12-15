"""Writes a reproducible FASTQ file of random 150-base reads.

    python3 make_fastq.py reads.fastq 1000000

Each read has a name line, the bases (A, C, G, T and a few N), a `+` line and
Phred+33 qualities. The same seed always gives the same file, so every
language in the benchmark reads exactly the same bytes.
"""

import random
import sys


def main() -> None:
    path = sys.argv[1]
    count = int(sys.argv[2]) if len(sys.argv) > 2 else 1_000_000
    rng = random.Random(2026)
    bases = "ACGT"
    with open(path, "w") as out:
        for i in range(count):
            length = 150
            seq = "".join(rng.choice(bases) if rng.random() > 0.002 else "N" for _ in range(length))
            qual = "".join(chr(33 + min(41, max(2, int(rng.gauss(34, 6))))) for _ in range(length))
            out.write(f"@read{i} sample=montreal-{i % 7}\n{seq}\n+\n{qual}\n")


if __name__ == "__main__":
    main()
