// Idiomatic Go: the standard library's full HTTP server.
package main

import "net/http"

func main() {
	http.HandleFunc("/", func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Type", "application/json")
		w.Write([]byte(`{"message": "Hello from BinX!", "version": 1}`))
	})
	http.ListenAndServe(":8081", nil)
}
