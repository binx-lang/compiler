// The core of k-mer counting (see kmers.bx).
package main

import "fmt"

func main() {
	const n, k = 200000000, 8
	size := int64(1)
	for i := 0; i < k; i++ {
		size *= 4
	}
	counts := make([]int64, size)
	x, code := int64(42), int64(0)
	for i := int64(0); i < n; i++ {
		x = (x*1103515245 + 12345) % 2147483648
		code = (code*4 + x/65536%4) % size
		if i >= k-1 {
			counts[code]++
		}
	}
	best, distinct := 0, 0
	for i := range counts {
		if counts[i] > counts[best] {
			best = i
		}
		if counts[i] > 0 {
			distinct++
		}
	}
	fmt.Printf("distinct %d, most frequent %d x %d\n", distinct, best, counts[best])
}
