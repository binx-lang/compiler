// The money.bx work in Go. Go has no decimal type in its standard library,
// so this uses whole cents in an int64; the tax is rounded by hand.
package main

import "fmt"

func main() {
	price, total := int64(1), int64(0)
	for i := int64(0); i < 5_000_000; i++ {
		qty := i%5 + 1
		line := price * qty
		tax := (line*14975 + 50000) / 100000 // 14.975%, half up
		total = total + line + tax
		price++
		if price > 10000 {
			price = 1
		}
	}
	fmt.Printf("%d.%02d\n", total/100, total%100)
}
