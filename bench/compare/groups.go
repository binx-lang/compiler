// 20,000 groups of 100 goroutines, each group with a channel of its own.
package main

import (
	"fmt"
	"time"
)

func main() {
	t := time.Now()
	done := make(chan int, 1024)
	for g := 0; g < 20_000; g++ {
		go func() {
			out := make(chan int, 100)
			for i := 0; i < 100; i++ {
				go func() { out <- i % 7 }()
			}
			sum := 0
			for i := 0; i < 100; i++ {
				sum += <-out
			}
			done <- sum
		}()
	}
	sum := 0
	for g := 0; g < 20_000; g++ {
		sum += <-done
	}
	fmt.Printf("%d in %d ms\n", sum, time.Since(t).Milliseconds())
}
