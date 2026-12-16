// The benchmark job in Java, written the usual way: the same totals as
// totals.cbl, totals.c and the BinX version, read 1 MB at a time into one
// reused buffer.
//   javac Totals.java && java Totals cobol_benchmark.dat
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;

public class Totals {
    static final int REC = 100, BLOCK = REC * 10_000;

    static long packed(byte[] b, int at, int size) {
        long n = 0;
        for (int i = at; i < at + size - 1; i++) {
            int x = b[i] & 0xFF, hi = x >> 4, lo = x & 15;
            if (hi > 9 || lo > 9) throw new IllegalStateException("bad packed decimal");
            n = n * 100 + hi * 10 + lo;
        }
        int x = b[at + size - 1] & 0xFF, d = x >> 4, sign = x & 15;
        if (d > 9 || sign < 10) throw new IllegalStateException("bad packed decimal");
        n = n * 10 + d;
        return (sign == 13 || sign == 11) ? -n : n;
    }

    public static void main(String[] args) throws IOException {
        if (args.length < 1) {
            System.err.println("usage: java Totals <file>");
            System.exit(2);
        }
        byte[] buf = new byte[BLOCK];
        long records = 0, cents = 0, negative = 0, tx = 0, typeA = 0;
        try (InputStream in = new FileInputStream(args[0])) {
            int n;
            while ((n = in.readNBytes(buf, 0, BLOCK)) > 0) {
                for (int at = 0; at + REC <= n; at += REC) {
                    long c = packed(buf, at + 10, 8);
                    cents += c;
                    if (c < 0) negative++;
                    tx += ((buf[at + 18] & 0xFF) << 24) | ((buf[at + 19] & 0xFF) << 16) | ((buf[at + 20] & 0xFF) << 8) | (buf[at + 21] & 0xFF);
                    if ((buf[at + 22] & 0xFF) == 0xC1) typeA++;
                    records++;
                }
            }
        }
        System.out.println("records " + records);
        System.out.println("balance_cents " + cents);
        System.out.println("negative " + negative);
        System.out.println("tx_count " + tx);
        System.out.println("type_a " + typeA);
        System.out.println("type_b " + (records - typeA));
    }
}
