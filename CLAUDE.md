# EQinvoice

Every electronic voucher of Ecuador's SRI (offline scheme): invoices, credit and debit notes,
purchase settlements, remission guides and withholdings, alone or in a lote. Written in Rust and
published on PyPI as `eqinvoice`. The visible name is **EQinvoice**; everything technical is
`eqinvoice`.

**One repository, three ways to use it:**

- **`crates/eqinvoice/`**: the library. It holds no storage, no configuration and no web framework:
  values in, documents out. Any system (a shop, an ERP) builds on it, through **`crates/python/`**,
  the Python module.
- **`crates/mcp/`**: the MCP server (`eqinvoice-mcp`) for one issuer. It owns a folder, the book, and
  is the only part that reads its settings or touches disk. It ships as a binary and inside the
  Python package.
- **`plugin/`** with **`.claude-plugin/marketplace.json`**: the server as a Claude Code plugin, in
  its own marketplace.

The library never depends on the other crates; the MCP crate only uses the library's public names,
and the Python crate only translates.

## Architecture

```
[a system] ──values──> [eqinvoice] ──signed XML──> [SRI reception] ──> [SRI authorization]
                            │
                            └──> [SRI registry]  (who holds a RUC, its establishments)

[assistant] ──stdio──> [eqinvoice-mcp] ──> eqinvoice
                            └──> the book: profile.json, clients/, drafts/, vouchers/, brand/
```

## Layout

```
Cargo.toml        the workspace: the version, the shared dependencies and the build profiles
pyproject.toml    the Python package maturin builds from crates/python; its version is Cargo's
crates/eqinvoice/ the library
  src/model.rs        the vouchers in the SRI's terms: Numbered inside Voucher (the priced kinds),
                      RemissionGuide and Withholding (AnyVoucher); totals, tax groups and payment
                      forms derive here
  src/codes.rs        the macro of the enums whose variants are the SRI's codes
  src/protocol.rs     every SRI code, rate, name, namespace and address, and KindFacts, the table
                      per kind (document code, root, info tag, schema, party, totals)
  src/amount.rs       cents and every way an amount is written
  src/access_key.rs   the 49-digit access key, also a lote's, and the issue date on the SRI's clock
  src/pricing.rs      price_line, tax_on and withhold: lines, IVA and retentions to the cent
  src/sales.rs        period_sales: a period's vouchers per IVA rate, as the IVA declaration asks
  src/xml.rs          Element: an XML read, written and put in canonical form
  src/document.rs     the XML builder of every kind and the RIMPE legends
  src/schema.rs       the check against the SRI's XSDs, compiled once per kind
  src/certificate.rs  what a certificate says: whose it is, its RUCs, its issuer as Java writes it
  src/signature.rs    the .p12 credential (the key that signs, past one that enciphers), XAdES-BES
  src/http.rs         the HTTP client: its timeout, its User-Agent and the certificates it trusts
  src/service.rs      Sri, the reception and authorization web services, lotes, and SimulatedSri
  src/registry.rs     the SRI's taxpayer registry, SimulatedRegistry and Taxpayer::issuer
  src/record.rs       an authorized record read back as Issued; read_voucher for a signed document,
                      from any signer, a 1.0.0 withholding included
  src/errors.rs       Error (SriUnavailable, VoucherInvalid, CredentialRefused, AssetInvalid)
  src/shapes.rs       the JSON schema of a day and an instant (feature `schema`)
  src/ride/           the printed copy: canvas.rs (the PDF), font.rs (Helvetica's widths), flow.rs
                      (paragraphs, tables and pages), codes.rs (Code 128 and QR), logo.rs,
                      labels.rs and sheet.rs, what each kind prints
  schemas/            the SRI's XSDs, as published
  labels/es.json      the printed words, as data
  tests/library/      one file per capability over the public names; builders.rs holds the shared
                      builders and server.rs a server on this machine
  tests/fixtures/     a .p12 with two keys as the BCE issues them, the logo files, documents/ (each
                      kind unsigned and authorized, byte for byte what must be written) and
                      bryancalisto/, vouchers another signer wrote (MIT, its license beside them)
crates/mcp/       the MCP server
  src/settings.rs     the only reader of the environment: EQINVOICE_BOOK, EQINVOICE_P12, its password
  src/book.rs         the only module that touches disk: the book's files and the numbering
  src/desk.rs         the decisions: issuer, parties, drafts of every kind with their preview,
                      issuing, checking
  src/model.rs        Profile, Draft (the voucher, numbered when issued), LegacyDraft (1.1's),
                      Previewed, Filed, Standing, SalesReport
  src/requests.rs     what each tool is asked for, with the descriptions the client reads
  src/server.rs       the table of tools, their hints and their answers
  icon.svg            the server's icon
crates/python/    the Python module
  src/bridge.rs       Bridge, how a value goes to Python and comes back
  src/classes.rs      the macros that make a struct a frozen dataclass and an enum a StrEnum
  src/records.rs      every record with its fields and defaults; errors.rs, functions.rs,
                      services.rs and ride.rs, the rest of the module
  stubs/              the types an editor reads, checked against the module by stubtest
plugin/           .claude-plugin/plugin.json (with its userConfig), .mcp.json, launch.py (fetches the
                  release's binary and starts it) and assets/icon.svg, the server's icon
tests/            the Python module, the packaged server and the plugin
scripts/          smoke_sri.py and smoke_registry.py, the live round trips
.github/          ci.yml (each system's wheel and binary built and tested, and the plugin validated;
                  master keeps the Rust cache), release.yml (what CI built of the tagged commit, to
                  PyPI and the release), assets/
```

## Version contract

The version is written in three places that must agree, and `tests/test_plugin.py` fails when they
do not: `Cargo.toml`, `plugin/.claude-plugin/plugin.json` and its entry in
`.claude-plugin/marketplace.json`. The plugin's description and keywords are the same in the
manifest and the marketplace, and its `assets/icon.svg` is the server's `icon.svg`, byte for byte.

A release is one commit named `v<x.y.z>` that bumps those three (and `Cargo.lock`) and replaces
`CHANGELOG.md` (no headers, versions or dates; one bullet per change, as what a user sees). Its tag
is unprefixed (`2.0.0`), pushed with `master`: `release.yml` waits for the CI of that commit and
builds nothing again. It publishes those wheels to PyPI through trusted publishing, skipping what
PyPI already has, and opens the GitHub release with `CHANGELOG.md`, the server's binaries and their
`SHA256SUMS`, which `launch.py` fetches.

## Development

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --exclude eqinvoice-python

python3.11 -m venv .venv
.venv/bin/pip install "maturin>=1.16,<2"
.venv/bin/maturin build --profile dev --out dist
.venv/bin/pip install --force-reinstall "$(ls "$PWD"/dist/*.whl)[dev]"
.venv/bin/ruff check crates/python/stubs plugin tests scripts
.venv/bin/ruff format --check crates/python/stubs plugin tests scripts
.venv/bin/mypy
.venv/bin/stubtest eqinvoice --allowlist crates/python/stubs-allowlist.txt
.venv/bin/pytest
claude plugin validate . && claude plugin validate plugin
```

A change to signing, the XML, the web services or the registry is also proven live with the
scripts in `scripts/`.

## Hard rules

1. **English everywhere** except the data the SRI itself fixes: its XML tags, codes and the
   Spanish printed labels.
2. **No comments.** Self-explanatory names. A one-line descriptive doc comment only where the code
   cannot say it (a contract, a unit, a behaviour that is not obvious), never on a module and never
   to repeat a name. The Python functions and the MCP requests keep theirs: they are what the caller
   reads.
3. **One home per fact.**
   - An SRI code, rate or name lives in `protocol.rs`; the payment, retention tax and subject
     tables are `PaymentForm`, `RetentionTax` and `SubjectType` in `model.rs`, whose codes are the
     SRI's. A schema's version is read from its file name.
   - A voucher's number is written by `voucher_number`, and its sequential by `sequential_code`.
   - A total is derived in `model.rs` (`subtotal`, `vat`, `total`, `tax_groups`, `payment_forms`),
     and the XML, the RIDE and the MCP read it from there.
   - The printed words live in `labels/`, and the MCP's descriptions read them too.
   - What the SRI's registry holds (a legal name, an address, the accounting duty, the regime and
     its RIMPE category, a trade name) is looked up, never typed in.
   - A field of a record is declared in `model.rs` and named again only in `records.rs` and in the
     stubs, which the compiler and stubtest hold to it.
4. **The library reads no configuration.** The caller passes the environment, the credential,
   the timeout and the logo; only the network's own variables (`HTTPS_PROXY`, `SSL_CERT_FILE`) reach
   the HTTP client. Only `crates/mcp/src/settings.rs` reads the server's settings.
5. **Fail with a reason.** Every failure is an `Error` of `errors.rs` (or the desk's `Broken`), and a
   caller can tell retry later (`SriUnavailable`) from fix the data (`VoucherInvalid`) from fix the
   signature (`CredentialRefused`). The server answers them as tool errors, in words. Nothing
   panics on what a caller, the SRI or the disk hands in.
6. **Nothing reaches the SRI without approval.** A voucher starts as a draft with a printed
   preview; only `issue_draft` signs and sends it, and the server's instructions ask for the user's
   approval first. A number is taken for good once signed, per environment, kind, establishment
   and point.
7. **The schemas are the SRI's.** Never edit the XSDs. A new schema version is a new file and its
   place in `KindFacts`. Where the SRI's ficha técnica asks for more than its published XSD, the
   check adds it in memory (`schema.rs` admits the popular business legend of annex 22), and the
   files stay as published.
8. **No secrets and no real taxpayers in the repo.** Tests use made-up RUCs, signatures are
   simulated, and the live scripts take the .p12 from the environment.
9. **No Python in the package.** Its classes and functions are made in Rust; the stubs are the only
   Python text it ships.

## Extending

- **A new voucher kind**: one more `VoucherKind` and its `KindFacts`; a type holding `Numbered` if
  `Voucher` does not fit it; its branches in `document.rs` and `record.rs`; its labels and its RIDE
  body in `sheet.rs`; its record in `crates/python` and the stubs; a desk draft and a tool; and
  `a_voucher` in the tests' builders with its pair in `fixtures/documents`, which put it through the
  round trips. The book gives it its own series on its own.
- **A new label language**: a new JSON file of the same shape; no code change.
- **A new logo kind**: a variant of `Logo` with its `drawn`, and its record in `crates/python`.
- **A new tool**: a method on `Desk` with its decision, its request in `requests.rs`, then a line in
  the table of `server.rs` that only translates arguments.
