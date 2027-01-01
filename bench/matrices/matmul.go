package main

import "fmt"

func matmul(a, b []int64, n int) []int64 {
	c := make([]int64, n*n)
	for i := 0; i < n; i++ {
		for k := 0; k < n; k++ {
			x := a[i*n+k]
			for j := 0; j < n; j++ {
				c[i*n+j] += x * b[k*n+j]
			}
		}
	}
	return c
}

func main() {
	n := 300
	a := make([]int64, n*n)
	b := make([]int64, n*n)
	for i := 0; i < n*n; i++ {
		a[i] = int64(i % 7)
		b[i] = int64(i % 5)
	}
	var check int64
	for r := 0; r < 5; r++ {
		c := matmul(a, b, n)
		check += c[r*1000+17]
	}
	fmt.Printf("check: %d\n", check)
}
