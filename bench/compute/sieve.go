package main

import "fmt"

func sieve(limit int) int {
	var marks []bool
	for i := 0; i < limit; i++ {
		marks = append(marks, true)
	}
	count := 0
	for i := 2; i < limit; i++ {
		if marks[i] {
			count++
			for j := i * i; j < limit; j += i {
				marks[j] = false
			}
		}
	}
	return count
}

func main() {
	total := 0
	for round := 0; round < 10; round++ {
		total += sieve(20000000)
	}
	fmt.Println("primes found:", total)
}
