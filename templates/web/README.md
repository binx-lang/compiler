# {{name}}

A web server written in [BinX](https://binx-lang.org).

```sh
binx run --watch main.bx      # start it; every save restarts it
curl localhost:8080           # {"message":"Bonjour from {{name}}!",...}
binx test                     # run the tests in routes_test.bx
binx build main.bx -o {{name}}   # one file to copy to a server
PORT=9000 ./{{name}}            # the port comes from PORT (8080 if unset)
```

- `routes.bx`: what each address answers. Add a line to the `match` for a new page.
- `main.bx`: starts the server.
- `routes_test.bx`: the tests.
- `binx.json`: the program may use the network, and no files. To read or write some, list the folders in `"sandbox"` ([how](https://binx-lang.org/docs/sandbox)).
