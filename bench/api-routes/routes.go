// routes.go: the same small API as routes.bx, with net/http's own routes.
package main

import (
	"encoding/json"
	"fmt"
	"net/http"
	"strconv"
)

type NewOrder struct {
	City    string  `json:"city"`
	Pallets int     `json:"pallets"`
	Fragile bool    `json:"fragile"`
	Email   string  `json:"email"`
	Note    *string `json:"note"`
}

func show(w http.ResponseWriter, r *http.Request) {
	id, _ := strconv.Atoi(r.PathValue("id"))
	q := r.URL.Query()
	page, err := strconv.Atoi(q.Get("page"))
	if err != nil {
		page = 1
	}
	city := q.Get("city")
	if city == "" {
		city = "Montreal"
	}
	theme := "light"
	if c, err := r.Cookie("theme"); err == nil {
		theme = c.Value
	}
	w.Header().Set("Content-Type", "text/plain; charset=utf-8")
	fmt.Fprintf(w, "%d %d %s %s", id, page, city, theme)
}

func store(w http.ResponseWriter, r *http.Request) {
	wrong := map[string]string{}
	if err := r.ParseForm(); err != nil {
		http.Error(w, err.Error(), 422)
		return
	}
	f := r.PostForm
	o := NewOrder{City: f.Get("city"), Email: f.Get("email")}
	if o.City == "" {
		wrong["city"] = "required"
	}
	if o.Email == "" {
		wrong["email"] = "required"
	}
	n, err := strconv.Atoi(f.Get("pallets"))
	if err != nil {
		wrong["pallets"] = "must be a whole number"
	}
	o.Pallets = n
	o.Fragile = f.Get("fragile") == "on" || f.Get("fragile") == "1"
	if note := f.Get("note"); note != "" {
		o.Note = &note
	}
	w.Header().Set("Content-Type", "application/json")
	if len(wrong) > 0 {
		w.WriteHeader(422)
		json.NewEncoder(w).Encode(wrong)
		return
	}
	json.NewEncoder(w).Encode(o)
}

func other(w http.ResponseWriter, r *http.Request) {
	fmt.Fprint(w, r.PathValue("id"))
}

func main() {
	mux := http.NewServeMux()
	mux.HandleFunc("GET /orders/{id}", show)
	mux.HandleFunc("POST /orders", store)
	for i := 0; i < 20; i++ {
		mux.HandleFunc(fmt.Sprintf("GET /area%d/{id}/items", i), other)
	}
	panic(http.ListenAndServe(":21992", mux))
}
