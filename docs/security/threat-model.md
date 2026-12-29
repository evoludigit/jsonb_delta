# Threat Model

## What is protected

The extension runs inside the PostgreSQL server process. A memory error in it could crash the server for everyone, or
expose or change data that the user has no right to. A wrong result could damage stored documents.

The attacker considered here can run SQL as an ordinary user, or controls some of the arguments that an application
passes: documents, values, paths or changesets. A superuser can do anything anyway.

Out of scope are PostgreSQL itself, the operating system, the network, and the application's own access rules.

## Threats

### Memory errors

Arguments are read, and results written, in PostgreSQL's binary format, with `unsafe` Rust and PostgreSQL's C functions.
This is the most serious threat, because the consequences are not limited to one session.

- `unsafe` is confined to three files, behind interfaces that safe code cannot misuse. The compiler forbids it elsewhere.
- Tests run on servers with assertions, and under Valgrind every night.
- An SQL user cannot supply the binary form directly: PostgreSQL validates every `jsonb` value it receives.

What remains: a mistake in those three files. The [checks](README.md#what-is-checked) look for
such mistakes; nothing proves their absence.

### Exhausted stack

A document nested deeply enough overflows the stack of code that recurses, which crashes the server.

- Functions that recurse refuse more than 1,000 levels. Paths have at most 1,000 segments.
- The other functions do not recurse into documents.

### Exhausted memory or time

- Array indexes, padding, the number of operations and the memory a call may use beyond its arguments are [limited](../api-reference.md#limits),
  so that a small argument cannot demand a large amount of memory.
- `statement_timeout` and `pg_cancel_backend` stop every function that walks a document.

What remains: work and memory grow with the size of the document and of the changeset, and the two multiply in
`jsonb_apply_changeset`, where each array operation searches its array. That function also holds the whole document in
memory in a form that can take 50 times its stored size, if it consists of many small objects. When the system refuses
it memory (a limit on address space, or `vm.overcommit_memory = 2`), the server process ends and PostgreSQL restarts all
connections, where PostgreSQL's own functions raise an "out of memory" error. Limit the size of what users may send, and set a
`statement_timeout`.

### Wrong results

- Functions are compared with a second implementation and with native SQL on random documents: see
  [What is checked](README.md#what-is-checked).
- What a function does not change is copied as it is, or converted without loss.
- An argument that makes no sense raises an error, and PostgreSQL then undoes the statement.
- Databases that do not use UTF-8 are [refused](../COMPATIBILITY.md#database-encoding), because text could not be converted
  without loss.

### SQL injection and privileges

- The functions build no SQL and run none. They open no files and no connections.
- They run with the rights of the caller (`SECURITY INVOKER`) and see only their arguments.

What remains: a user who controls a path or changeset can change any part of the document it is applied to.

### Disclosure

Error messages quote up to 100 characters of a path, and name keys and types. They do not quote values of the
document. PostgreSQL itself writes the statement that failed to its log, values included.

### Dependencies and releases

- There are three direct dependencies: `pgrx`, `serde` and `serde_json`. `Cargo.lock` fixes all versions, and
  `cargo deny` checks them.
- Workflows use third-party actions only at a fixed commit, and releases can be
  [verified](../quick-start.md#verifying-a-release).

What remains: a dependency that turns malicious before anyone reports it, and access to the maintainer's account.
