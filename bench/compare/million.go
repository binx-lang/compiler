package main

import (
	"fmt"
	"sync"
	"time"
)

func main() {
	n := 1_000_000
	var mu sync.Mutex
	cond := sync.NewCond(&mu)
	released := false
	done := make(chan int, 1024)
	t0 := time.Now()
	for i := 0; i < n; i++ {
		go func(i int) {
			mu.Lock()
			for !released {
				cond.Wait()
			}
			mu.Unlock()
			done <- i
		}(i)
	}
	t1 := time.Now()
	time.Sleep(500 * time.Millisecond)
	mu.Lock()
	released = true
	cond.Broadcast()
	mu.Unlock()
	sum := 0
	for i := 0; i < n; i++ {
		sum += <-done
	}
	t2 := time.Now()
	fmt.Printf("spawned %d in %d ms, all finished %d ms later, sum = %d\n", n, t1.Sub(t0).Milliseconds(), t2.Sub(t1).Milliseconds()-500, sum)
}
