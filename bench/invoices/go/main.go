// money.bx with shopspring/decimal, Go's most used decimal library.
package main

import (
	"fmt"

	"github.com/shopspring/decimal"
)

func main() {
	cent := decimal.RequireFromString("0.01")
	rate := decimal.RequireFromString("0.14975")
	hundred := decimal.NewFromInt(100)
	price := cent
	total := decimal.Zero
	for i := int64(0); i < 5_000_000; i++ {
		qty := decimal.NewFromInt(i%5 + 1)
		line := price.Mul(qty)
		tax := line.Mul(rate).Round(2) // half away from zero
		total = total.Add(line).Add(tax)
		price = price.Add(cent)
		if price.GreaterThan(hundred) {
			price = cent
		}
	}
	fmt.Println(total.StringFixed(2))
}
