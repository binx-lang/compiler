"""
Makes a mainframe-style data file for the COBOL vs BinX benchmark: fixed
100-byte records, no line breaks, text in EBCDIC (code page 037), as an IBM
mainframe writes it. Layout, as a COBOL copybook:

    01  CUSTOMER-RECORD.
        05  CUST-ID        PIC X(10).                  EBCDIC, "CUST123456"
        05  BALANCE        PIC S9(15)  COMP-3.         8 bytes, cents
        05  TX-COUNT       PIC S9(9)   COMP.           4 bytes, big-endian
        05  REC-TYPE       PIC X.                      "A" or "B"
        05  PAYLOAD        PIC X(77).                  space-padded text

The records come from a 10 MB pool (104,857 random records) written again and
again, each time rotated by a random number of records. Every copy of the pool
holds each record exactly once, so the right answers are known without
reading the file back; they are written next to it (<file>.expected.json) for
both programs to be checked against.

    python3 make_data.py                     2 GB, cobol_benchmark.dat
    python3 make_data.py --gb 5 --out big.dat --seed 7
"""
import argparse
import json
import random
import struct
import time

RECORD = 100


def to_comp3(value: int, num_bytes: int = 8) -> bytes:
    """IBM packed decimal (COMP-3): two digits a byte, the sign in the last
    half-byte (C positive, D negative). 8 bytes hold 15 digits:
    +12345 -> 00 00 00 00 00 12 34 5C."""
    digits = num_bytes * 2 - 1
    if abs(value) >= 10**digits:
        raise ValueError(f"{value} needs more than {digits} digits")
    sign = "D" if value < 0 else "C"
    return bytes.fromhex(f"{abs(value):0{digits}d}{sign}")


def build_pool(size: int, rng: random.Random):
    """size bytes of whole records, and the totals of those records."""
    totals = {"records": 0, "balance_cents": 0, "negative": 0, "tx_count": 0, "type_a": 0, "type_b": 0}
    pool = bytearray()
    for _ in range(size // RECORD):
        cust_id = f"CUST{rng.randint(100000, 999999)}".encode("cp037")
        balance = rng.randint(-5_000_000, 50_000_000)  # -$50,000.00 to +$500,000.00
        tx_count = rng.randint(1, 10_000)
        rec_type = rng.choice("AB")
        if rec_type == "A":
            payload = f"MORTGAGE-RATE-0525-REGION-{rng.randint(10, 99):02d}"
        else:
            # A made-up bank code (BIC): not a real bank's.
            payload = f"WIRE-SWIFT-BNXBCAMM-REF-{rng.randint(10000, 99999)}"
        record = (
            cust_id
            + to_comp3(balance, 8)
            + struct.pack(">i", tx_count)
            + rec_type.encode("cp037")
            + payload.ljust(77).encode("cp037")
        )
        assert len(record) == RECORD
        pool += record
        totals["records"] += 1
        totals["balance_cents"] += balance
        totals["negative"] += balance < 0
        totals["tx_count"] += tx_count
        totals["type_a" if rec_type == "A" else "type_b"] += 1
    return pool, totals


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--gb", type=float, default=2.0, help="size in GiB (rounded up to whole 10 MB pools)")
    ap.add_argument("--out", default="cobol_benchmark.dat")
    ap.add_argument("--seed", type=int, default=42, help="same seed, same file")
    args = ap.parse_args()

    rng = random.Random(args.seed)
    pool, totals = build_pool(10 * 1024 * 1024, rng)
    copies = -(-int(args.gb * 1024**3) // len(pool))

    start = time.time()
    with open(args.out, "wb") as f:
        for _ in range(copies):
            # Rotate by whole records, so records never straddle a cut.
            cut = rng.randrange(totals["records"]) * RECORD
            f.write(pool[cut:])
            f.write(pool[:cut])
    elapsed = time.time() - start

    expected = {k: v * copies for k, v in totals.items()}
    expected["bytes"] = len(pool) * copies
    with open(args.out + ".expected.json", "w") as f:
        json.dump(expected, f, indent=2)
    print(f"Wrote {expected['bytes'] / 1024**3:.2f} GiB ({expected['records']:,} records) in {elapsed:.1f} s")
    print(f"Answers in {args.out}.expected.json")


if __name__ == "__main__":
    main()
