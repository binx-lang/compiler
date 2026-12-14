// The money.bx work in C. C has no decimal type, so this uses whole cents in
// an int64, as C programs usually do: the tax is rounded to the cent by hand.
#include <stdio.h>
#include <stdint.h>
int main(void) {
    int64_t price = 1, total = 0;
    for (int64_t i = 0; i < 5000000; i++) {
        int64_t qty = i % 5 + 1;
        int64_t line = price * qty;
        int64_t tax = (line * 14975 + 50000) / 100000;  // 14.975%, half up
        total = total + line + tax;
        price = price + 1;
        if (price > 10000) price = 1;
    }
    printf("%lld.%02lld\n", (long long)(total / 100), (long long)(total % 100));
    return 0;
}
