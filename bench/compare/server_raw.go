// Same minimal HTTP as the BinX server: one goroutine per connection.
package main

import (
	"bytes"
	"fmt"
	"net"
)

func route(path []byte) string {
	status, body := "200 OK", `{"message": "Hello from BinX!", "version": 1}`
	switch string(path) {
	case "/":
	case "/health":
		body = `{"status": "ok"}`
	default:
		status, body = "404 Not Found", `{"error": "not found"}`
	}
	return fmt.Sprintf("HTTP/1.1 %s\r\nContent-Type: application/json\r\nContent-Length: %d\r\n\r\n%s", status, len(body), body)
}

func handle(c net.Conn) {
	defer c.Close()
	buf := make([]byte, 65536)
	for {
		n, err := c.Read(buf)
		if err != nil {
			return
		}
		parts := bytes.SplitN(buf[:n], []byte(" "), 3)
		if len(parts) < 2 {
			return
		}
		if _, err := c.Write([]byte(route(parts[1]))); err != nil {
			return
		}
	}
}

func main() {
	l, err := net.Listen("tcp", ":8085")
	if err != nil {
		panic(err)
	}
	for {
		c, err := l.Accept()
		if err != nil {
			continue
		}
		go handle(c)
	}
}
