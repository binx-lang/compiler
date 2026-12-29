# Roadmap

What's being built, what comes next, and what comes later. Finished work moves to [Already here](#already-here), and the [changelog](../CHANGELOG.md) tells its story. Something missing? [Ideas](../IDEAS.md) are welcome.

## Being built now

What the days go to, right now.

- **The first release** (Tools): BinX 0.1.0 comes out in January 2027. From then on, code that compiles [keeps compiling](stability.md).
- **Faster encryption and signatures** (Speed): HTTPS, stored data and login tokens, up to five times faster.
- **kubernetes** (Packages): programs that start, watch and repair what runs in a Kubernetes cluster.
- **mongodb** (Packages): the MongoDB database, with documents that fill your own types.

## Next

Decided, and roughly in this order within each subject.

- **HTTP/2** (Web): many requests share one connection, in the web server and in the client. Your code stays the same. Today it works in the `grpc` package.
- **HTTP/3** (Web): faster on phones and bad networks, on a `quic` package. The messages it travels on ([UDP](stdlib.md)) are here already.
- **Unix sockets** (Web): talk to programs on the same machine, such as Docker.
- **Native apps** (Packages): windows, buttons, forms and drawing, with the system's own controls. macOS and Linux first.
- **ssh** (Packages): run commands and copy files on another machine.
- **More databases** (Packages): SQL Server and Cassandra.
- **More services** (Packages): Docker, Azure, Vault and LDAP.
- **pdf** (Packages): make invoices, tickets and reports.
- **Waiting on several channels at once** (Language): `select`, for whichever message comes first.
- **Leaving early** (Language): `let user = find(email) ?? return`, when there's nothing to go on with.
- **Numbers of an exact size** (Language): from `UInt8` to `Int128`, for file formats, networks and devices.
- **Lists joined with `+`** (Language): `morning + evening`, as text joins today.
- **A loop on every core** (Speed): `parallel for` splits one big computation, in one line.
- **Big data shared without copies** (Speed): many processes read the same large list, and nobody can change it.
- **More text encodings** (Data): files from Japan, China, Korea and Russia, and a good guess when nobody says which one it is.
- **Tests that can't reach the internet by accident** (Tools): a forgotten pretend answer stops the test, instead of sending a real request.
- **Editor extensions in one click** (Tools): from the marketplaces of VS Code and JetBrains, and colors in Neovim, Helix and Zed. [Every editor today](editors.md#setting-it-up).
- **Searching packages by name** (Tools): `binx add` takes an address today.
- **Helpful warnings** (Tools): a loop that copies a whole list on every turn, and a program that ends while its processes still work.

## Later

Bigger steps, for after the launch. Their order may still change.

- **A web framework** (Web): models, forms, logins, sessions and pages, together in one package, on the web server that's here today.
- **New code without a restart** (Web): update a running server, and no connection drops.
- **Lists made while you read them** (Language): `yield`, to go through 10 GB with little memory.
- **Values worked out while building** (Language): a table or a file layout computed once, by the compiler.
- **BinX, written in BinX** (Language): the compiler itself.
- **Tuned by a real run** (Speed): the compiler watches your program work, then builds it again for what it really does.
- **Even smaller processes** (Speed): when the compiler can prove how much memory one needs.
- **On the graphics card** (Speed): the `matrix` package first, then your own functions.
- **More of COBOL** (Data): tables inside records, printed number formats, interest and day counts.
- **A tuning advisor** (Tools): say what the program does and where it runs, and get the settings that suit it, with what each one costs.
- **Tidy SQL** (Tools): `binx fmt` lays out the SQL in your code too.
- **Sensors and pins** (Devices): GPIO, I2C, SPI and serial ports on Linux boards such as the Raspberry Pi.
- **Microcontrollers** (Devices): BinX with no operating system under it, where a pressed button arrives as a message.
- **Drivers** (Devices): BinX inside the Linux kernel, under stricter rules.

## Where BinX runs, and where it will

| System | Processor | |
|---|---|---|
| macOS | Apple Silicon | **today** |
| Linux: servers, PCs, any distribution | Intel and AMD | **today** |
| Linux: cloud servers, Raspberry Pi 4 and 5 | ARM, 64 bits | **today** |
| macOS | Intel | later |
| Windows | Intel, AMD and ARM | later |
| Android, iPhone and iPad | ARM | later, as the fast core of an app |
| Linux on RISC-V, and on older 32-bit ARM boards | RISC-V, ARMv7 | later |
| Microcontrollers: STM32, ESP32, RP2040 | Cortex-M, RISC-V, Xtensa | later |
| IBM mainframes | s390x | last, if people need it |

## Already here

The short version. Every link has the whole story.

- **The language:** optionals instead of `null`, failures you can't forget, enums, generics, interfaces, closures and exact decimals. [The guide](language.md)
- **Millions of processes:** small, isolated, with channels, supervisors that restart what crashes, and clusters of machines. [Concurrency](concurrency.md)
- **The web:** a server with typed routes, HTTPS, WebSockets, uploads and downloads, and a client with retries and time limits. [Web requests](web.md)
- **Databases:** SQLite built in; PostgreSQL, MySQL and Redis as packages; SQL checked against your migrations while compiling. [Databases](databases.md)
- **Packages:** more than 90 official ones, from queues and logins to Kafka, matrices and image files. [Packages](packages.md)
- **Tools:** tests with coverage, a formatter, a profiler, a language server, and skills that teach AI assistants to write BinX. [The `binx` command](cli.md)
- **Safety:** programs that can only reach what you allow, permissions for packages, and a strict mode for critical systems. [Security](security-guide.md)
- **Science and business:** DNA reads, matrices, and mainframe files from COBOL. [What BinX is good for](use-cases.md)
