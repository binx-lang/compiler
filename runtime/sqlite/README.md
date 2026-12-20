# SQLite 3.55.0

The SQLite database engine, copied unchanged from the official amalgamation:

- Source: https://sqlite.org/2026/sqlite-amalgamation-3550000.zip (3,076,745 bytes)
- SHA3-256 of the zip: d1ae05ff834bde94ce8d795034d3727ea12fae09711b96703539ba580b824214, as published on https://sqlite.org/download.html
- Files kept: `sqlite3.c` and `sqlite3.h`
- License: public domain (https://sqlite.org/copyright.html)

BinX's glue is `runtime/sqlite.c`; the `sqlite` module is `std/sqlite.bx`.
The compiler builds these files, with the options in `sqlite_objects`
(src/main.rs), the first time a program imports `sqlite`, and keeps the
objects in ~/.binx/cache. Programs that don't use SQLite don't contain it.

To update: download the new amalgamation from sqlite.org, check its
SHA3-256 against the one the download page publishes, replace the two
files, and update the version here, in src/sbom.rs and in NOTICE.
