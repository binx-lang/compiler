package main

import (
	"fmt"
	"strconv"
)

func ints() int64 {
	m := map[int64]int64{}
	x := int64(1)
	for i := int64(0); i < 1_000_000; i++ {
		x = (x*1_103_515_245 + 12_345) % 2_147_483_648
		m[x] = i
	}
	hits, y := int64(0), int64(1)
	for i := int64(0); i < 10_000_000; i++ {
		y = (y*1_103_515_245 + 12_345) % 2_147_483_648
		if i%2 == 0 {
			hits += m[y]
		} else if v, ok := m[i]; ok {
			hits += v
		} else {
			hits += 1
		}
		hits %= 1_000_000_007
	}
	z := int64(1)
	for i := 0; i < 500_000; i++ {
		z = (z*1_103_515_245 + 12_345) % 2_147_483_648
		delete(m, z)
	}
	return hits + int64(len(m))
}

func strs() int64 {
	m := map[string]int64{}
	for i := int64(0); i < 200_000; i++ {
		m["key-"+strconv.FormatInt(i, 10)] = i
	}
	total := int64(0)
	for round := int64(0); round < 5; round++ {
		for i := int64(0); i < 200_000; i++ {
			total += m["key-"+strconv.FormatInt(i+round, 10)]
		}
	}
	return total + int64(len(m))
}

func main() { fmt.Println(ints()); fmt.Println(strs()) }
