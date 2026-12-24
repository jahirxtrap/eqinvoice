<p align="center">
  <img src="https://raw.githubusercontent.com/jahirxtrap/eqinvoice/master/.github/assets/banner.png" alt="EQinvoice" width="760">
</p>

Every electronic voucher of **Ecuador's SRI** (offline scheme): invoices, credit and debit notes,
purchase settlements, remission guides and withholdings. Build the voucher, sign it XAdES-BES with
the issuer's .p12, send it alone or in a lote, read the authorization back and print the RIDE. Use
it as a **library** inside your own system, as an **MCP server** that lets an assistant draft,
preview, issue and follow one issuer's vouchers, or as the **Claude Code plugin** that sets that
server up in one step.

The same signature also signs **PDF documents**, such as contracts, in any country: a preview to
approve, a PAdES signature, and the check of whoever signed a PDF. That part needs nothing of the
SRI.

<p align="center">
  <a href="https://pypi.org/project/eqinvoice/">PyPI</a> ·
  <a href="https://github.com/jahirxtrap/eqinvoice#library">Library</a> ·
  <a href="https://github.com/jahirxtrap/eqinvoice#claude-code-plugin">Claude Code plugin</a> ·
  <a href="https://github.com/jahirxtrap/eqinvoice#mcp-server">MCP server</a>
</p>

```
[your system] ──values──> [eqinvoice] ──signed XML──> [SRI reception] ──> [SRI authorization]
[assistant]   ──MCP────> [eqinvoice-mcp] ──> the book (clients, drafts, vouchers)
```

---

## Install

```bash
pip install eqinvoice           # the library
pip install "eqinvoice[mcp]"    # with the MCP server
```

Python 3.11 or newer on Linux, macOS or Windows, for x86-64 and ARM. The library and the server are written in Rust and bring everything they need: installing them pulls in no other package. In Claude Code, the [plugin](https://github.com/jahirxtrap/eqinvoice#claude-code-plugin) installs everything in one step.

## Capabilities

- **Vouchers**: invoices (factura 1.1.0), credit notes (nota de crédito 1.1.0), debit notes (nota de débito 1.0.0), purchase settlements (liquidación de compra 1.1.0), remission guides (guía de remisión 1.1.0) and withholdings (comprobante de retención 2.0.0), checked against the SRI's own XSD before they leave.
- **Lote**: up to 50 signed vouchers sent at once under their own access key, with each one's authorization read back.
- **Access key**: the 49-digit clave de acceso with its modulo 11 check digit, and the issue date on the SRI's clock.
- **Signature**: XAdES-BES with the issuer's .p12 and its password, refused with a reason when it is missing, unreadable, out of date, not for signing or another taxpayer's. A .p12 holding a key to encipher besides the one to sign, as the Banco Central del Ecuador issues them, signs with the key whose certificate is for digital signature. The certificate's issuer is written as Java writes it, the way the SRI's validator compares it.
- **SRI web services**: reception and authorization, in the test environment (celcer) or in production (cel).
- **Reading back**: an authorized record or a signed document, from this library or any other signer, read back as the voucher it carries, withholdings of the older 1.0.0 format included.
- **Taxpayer registry**: a RUC looked up in the SRI's public registry (legal name, standing, regime and RIMPE category, accounting duty, establishments and their trade names), and the issuer its vouchers name, with the legend of its regime.
- **SRI catalogs**: the payment forms as `PaymentForm`, the IVA rates by their codes, and voucher numbers written as the SRI prints them.
- **Priced lines**: a line's subtotal and IVA worked out to the cent from its quantity, unit price, discount and the SRI's rate code.
- **Retentions**: a withholding's values worked out to the cent, IVA retentions checked against the SRI's table of codes.
- **Period sales**: the vouchers of a month, or any period, added up per IVA rate as the IVA declaration asks for them, debit notes adding to the invoices and credit notes offsetting them.
- **Printed copy (RIDE)**: an A4 page or an 80 mm strip, with the SRI's full block of totals and the access key as a barcode (page) or a QR code (strip).
- **Logo**: a picture, or a mark and a name drawn as vectors, set beside each other as a lockup.
- **Labels**: the printed words are data. Spanish by default, as the SRI prints them; any file of the same shape replaces them.
- **PDF signatures**: any PDF signed with a .p12 of any authority, with an RSA or an elliptic curve key, as PAdES (ETSI EN 319 142, baseline B, or T with a timestamping authority). The original's bytes and the signatures it already has stay as they are.
- **PDF verification**: whose signatures a PDF has, whether the document is still what each one signed, what was added since, and whether their authority is one you trust.
- **Simulation**: a simulated signature, SRI and registry that answer on the spot, for development and tests; the simulated SRI also returns a number sent under a second access key, as the real one does.

---

## Library

```python
from datetime import UTC, datetime
from decimal import Decimal
from pathlib import Path

from eqinvoice import (
    Buyer,
    BuyerKind,
    Environment,
    Issuer,
    Payment,
    PaymentForm,
    SriWebServices,
    Voucher,
    VoucherKind,
    access_key,
    issue_date,
    price_line,
    read,
    read_credential,
    sign_voucher,
)
from eqinvoice.ride import ImageLogo, Layout, render

issuer = Issuer(
    legal_name="ACME COMERCIAL S.A.S.",
    ruc="1790011223001",
    head_office_address="AV. AMAZONAS N10-20, QUITO",
    keeps_accounts=True,
)
credential = read_credential(Path("signature.p12"), "p12 password")
now = datetime.now(UTC)
issued_on = issue_date(now)
line = price_line("SKU-1", "Cafe molido (500 g)", Decimal("1"), Decimal("10.00"), "4")
voucher = Voucher(
    kind=VoucherKind.INVOICE,
    environment=Environment.TEST,
    access_key=access_key(
        issued_on, VoucherKind.INVOICE, issuer.ruc, Environment.TEST, "001", "001", 1
    ),
    establishment="001",
    point="001",
    sequential=1,
    establishment_address="AV. AMAZONAS N10-20, QUITO",
    issued_on=issued_on,
    buyer=Buyer(BuyerKind.CEDULA, "1710034065", "Ana Perez", "ana@example.com"),
    lines=(line,),
    payments=(Payment(PaymentForm.WITHOUT_FINANCIAL_SYSTEM, Decimal("11.50")),),
)

document = sign_voucher(voucher, issuer, credential, now)
sri = SriWebServices(Environment.TEST)
reception = sri.send(document)
answer = sri.authorize(voucher.access_key)

if answer is not None and answer.authorized:
    issued = read(answer.record)
    page = render(issued, Layout.PAGE, logo=ImageLogo(Path("logo.png")))
    strip = render(issued, Layout.TICKET, logo=ImageLogo(Path("logo.png")))
```

- **What to keep**: `answer.record` is the authorized XML, the voucher with tax validity. Store it: `read(record)` gives the voucher back and `render` prints it whenever it is needed.
- **Still processing**: `authorize` gives `None` while the SRI has not answered yet; ask again later with the same access key.
- **Sent twice**: `reception.already_there` is true when the SRI already holds that access key, so its answer waits at the authorization service.
- **Number taken**: `reception.number_taken` is true when the SRI already has that number (RUC, establishment, point, kind and sequential) under another access key, as when another system issues from the same point; nothing was kept, so number the voucher again with the next free sequential, sign it and send it.
- **Numbering**: the establishment, the emission point and the sequential belong to the caller's system. A sequential is never reused, and a voucher sent again keeps its access key.
- **Signed documents**: `read_voucher(document)` gives back the voucher a signed or unsigned document carries, of any kind and from any signer, a withholding of the older 1.0.0 format included. A debit note's reason that none of its taxed bases takes reads as a line at 0 %.
- **Whose signature**: `details(credential).rucs` lists the RUCs the certificate names, in its organizationIdentifier or in its certification entity's own field, so a system can check a .p12 the moment it is uploaded.
- **Declaring**: `period_sales(vouchers, since, until)` adds up the authorized vouchers issued between both days per IVA rate: `gross` is the invoiced base, `net` that base less the credit notes and `vat` its IVA, the three columns of the monthly IVA declaration. Debit notes add up like invoices; settlements, guides and withholdings are no sales. Pass only what the SRI authorized.

### Every kind

`Voucher` is every priced kind; `RemissionGuide` and `Withholding` carry their own shape. The three
share the numbering of `Numbered` (kind, environment, access key, establishment, point, sequential,
establishment address, issue date), and `sign_voucher`, `read`, `read_voucher` and `render` take
any of them (`AnyVoucher`).

| Kind | Type | What it carries |
|---|---|---|
| `INVOICE` | `Voucher` | `buyer`, `lines`, `payments` |
| `CREDIT_NOTE` | `Voucher` | `buyer`, `lines`, `modified` (the invoice it credits and why) |
| `DEBIT_NOTE` | `Voucher` | `buyer`, `lines` as its charges (each description is a reason, each line keeps its IVA rate), `modified`, `payments` |
| `PURCHASE_SETTLEMENT` | `Voucher` | `buyer` as the supplier (with `address`), `lines`, `payments` |
| `REMISSION_GUIDE` | `RemissionGuide` | `carrier`, `plate`, `departure`, `starts_on`, `ends_on`, `recipients` (each with its `items` and the `Reference` it carries) |
| `WITHHOLDING` | `Withholding` | `subject`, `fiscal_period`, `documents`: each `SupportDocument` with its `taxes`, `retentions` and `payments` |

```python
from eqinvoice import RetentionTax, tax_on, withhold

tax_on(Decimal("100"), "4")                                      # IVA 15 % over 100: 15.00
withhold(RetentionTax.INCOME, "303", Decimal("100"), Decimal("10"))  # income tax, its percentage
withhold(RetentionTax.VAT, "1", Decimal("15"))                       # IVA: code 1 is 30 %
```

A final consumer can only buy: every other kind names its party. A foreign party is
`BuyerKind.FOREIGN`; a withholding over one also says whether it is a person or a company
(`SubjectType`).

Every kind also takes `extra`, pairs of name and value for its additional information
(`infoAdicional`), as in `extra=(("Orden de compra", "OC-12"),)`. The party's email and the RUC of
the issuer's system provider go there on their own, as `Email` and `RUC Proveedor`. The SRI takes
15 fields in all, each name and value of 1 to 300 characters; a voucher with more is refused.

### Lote

```python
from eqinvoice import batch

lote_key = access_key(issued_on, VoucherKind.INVOICE, issuer.ruc, Environment.TEST, "001", "900", 1)
sri.send(batch(documents, issuer.ruc, lote_key))
answers = sri.authorize_batch(lote_key)   # {access key of each voucher: Authorization}
```

A lote takes up to 50 signed vouchers and 500 KB, under an access key of its own: its series and
sequential belong to lotes only. The SRI must have authorized the issuer to send lotes.

<details>
<summary><b>Amounts and codes</b></summary>

- **Lines**: `subtotal` is the line before IVA (quantity times unit price minus discount) and `vat` its tax, both to two decimals. `price_line(code, description, quantity, unit_price, rate_code, discount)` works them out, rounding halves up. The voucher adds them up per rate.
- **IVA rate codes** (`rate_code`): the SRI's table, for example `"4"` for 15 %, `"0"` for 0 %, `"6"` not subject to IVA, `"7"` exempt.
- **Payment forms** (`Payment.form`): a `PaymentForm`, the SRI's table by its codes: `WITHOUT_FINANCIAL_SYSTEM` (`"01"`, cash), `DEBT_COMPENSATION` (`"15"`), `DEBIT_CARD` (`"16"`), `ELECTRONIC_MONEY` (`"17"`), `PREPAID_CARD` (`"18"`), `CREDIT_CARD` (`"19"`), `WITH_FINANCIAL_SYSTEM` (`"20"`, transfer) and `ENDORSED_SECURITIES` (`"21"`). Payments of the same form are added up, and a record with a code outside the table is refused.
- **Numbers**: `voucher_number(establishment, point, sequential)` writes a voucher's number as the SRI prints it, `001-002-000000015`, the same `Voucher.number` gives.
- **Credit and debit notes**: `modified=Modified(number, issued_on, reason)` names the invoice they correct; credit notes carry no payments, and a debit note's reasons are its lines.
- **IVA retention codes**: the SRI's table, `"9"` 10 %, `"10"` 20 %, `"1"` 30 %, `"11"` 50 %, `"2"` 70 %, `"3"` 100 %, `"7"` and `"8"` 0 %. Income tax and ISD codes come from the ATS catalog and bring their percentage.
- **Final consumer**: `Buyer(BuyerKind.FINAL_CONSUMER)`. The voucher writes the SRI's own name and number for it.
- **RIMPE**: an issuer in the RIMPE carries its legend, `CONTRIBUYENTE RÉGIMEN RIMPE` as an entrepreneur (`rimpe=True`) or `CONTRIBUYENTE NEGOCIO POPULAR - RÉGIMEN RIMPE` as a popular business (`popular_business=True`); `Taxpayer.issuer()` sets both from the registry. The SRI's published schema only admits the first legend, so the check before sending also admits the second, as its ficha técnica (2.34, annex 22) requires.

</details>

<details>
<summary><b>When something fails</b></summary>

- **`SriUnavailable`**: the SRI could not be reached or failed on its side. Nothing is lost: send the same document again later.
- **`VoucherInvalid`**: the voucher breaks the SRI's schema (the message names every reason), weighs more than the 320 KB the SRI takes, or the record holds no voucher. Fix the data; sending it would only be returned.
- **`CredentialRefused`**: the signature cannot sign. `problem` says why: `missing`, `unreadable` (wrong password or not a .p12), `out_of_date`, `not_for_signing` (no certificate in it is for signing or, for a voucher, none carries the digitalSignature key usage with an RSA key) or `not_the_issuers` (the certificate names RUCs and none is the issuer's; one that names none is left to the SRI).
- **`PdfRefused`**: the PDF cannot be read, or cannot be signed as asked; the message says why.
- **`TimestampUnavailable`**: the timestamping authority gave no timestamp. Nothing was signed: ask again, or sign without it.
- **Turned down**: `answer.authorized` is false and `answer.messages` carry the SRI's codes and texts, as it wrote them.
- **`ValueError`** from `render` or `read_labels`: a logo, its typeface or a labels file does not read or cannot be drawn, and the message names the file.

</details>

<details>
<summary><b>Coming from 1.x</b></summary>

The names, the types and what each function does are those of 1.2. What changed:

- **Two modules**: everything is imported from `eqinvoice` and `eqinvoice.ride`. `from eqinvoice.access_key import check_digit` becomes `from eqinvoice import check_digit`.
- **Documents are bytes**: `build` gives the unsigned XML as bytes and `sign` takes it so; neither handles lxml elements any more.
- **`Credential`**: `certificate` is the certificate in DER, and the key stays inside.
- **Web services and registry**: `SriWebServices(environment, timeout=30, host=None)` and `SriRegistry(timeout=30, host=None)`. `host` points them at another address, such as a test server's; `verify` and `transport` are gone. They check the server against Mozilla's certificates, or those of the file `SSL_CERT_FILE` names, and go through the proxy `HTTPS_PROXY` names.
- **Logos**: `Logo` is `ImageLogo` or `MarkLogo`; a class with its own `flowable` is not drawn.
- **Errors**: an XML, a date or an amount that does not read raises `VoucherInvalid`.

</details>

### Taxpayer registry

```python
from eqinvoice import SriRegistry

taxpayer = SriRegistry().find("1791234567001")
if taxpayer is not None and taxpayer.active:
    issuer = taxpayer.issuer(trade_name="Acme Shop")
```

- **Nobody holds it**: `find` gives `None`. A registry that cannot be reached raises `SriUnavailable`.
- **Who asks**: the registry and the web services see the library by name, `eqinvoice/<version> (+its repository)`, as the User-Agent.
- **The issuer**: `taxpayer.issuer()` names the head office address the registry lists. A withholding agent or a special taxpayer passes its resolution or number (`withholding_agent=`, `special_taxpayer=`), which the registry does not publish.

### Logo

- **A mark and a name**: `MarkLogo(mark=Path("mark.svg"), name=Path("name.svg"), font=Path("Brand.ttf"))`. The mark is an SVG of rectangles and straight paths; the name is an SVG `<text>` whose runs carry their colours (a `<tspan>` for a second colour), set in the font given. They sit as a lockup: for a mark 28 high the name is 17 and the gap 8, the proportion `name_size` and `gap` change, and the name's own glyphs (ascenders and descenders included) are centred on the mark.
- **A picture**: `ImageLogo(Path("logo.png"))`, drawn at the logo's height keeping its proportions. `ImageLogo(path, one_ink_path=Path("logo-black.png"))` gives the thermal strip its own black version.
- **No logo**: leave `logo` out and the issuer's box takes the space.

On the A4 page the logo goes above the issuer's box, in colour. On the strip it goes on top, in one ink.

### Labels

`default_labels()` holds the Spanish words the SRI prints. To change them, copy `crates/eqinvoice/labels/es.json`, edit the values and pass `labels=read_labels(Path("labels.json"))` to `render`. The keys stay as they are.

### PDF documents

```python
from datetime import datetime
from pathlib import Path

from eqinvoice import read_credential
from eqinvoice.pdf import SignatureRequest, preview, sign_preview, verify

credential = read_credential(Path("signature.p12"), "p12 password")
now = datetime.now().astimezone()
request = SignatureRequest(language="en", reason="I agree to the terms")

shown = preview(Path("deal.pdf").read_bytes(), request, credential, now)
Path("deal-preview.pdf").write_bytes(shown.document)      # show it, and wait for the approval

signed = sign_preview(shown.document, credential, now)
Path("deal-signed.pdf").write_bytes(signed)

for signature in verify(signed, trusted=[Path("authority.pem").read_bytes()]):
    print(signature.signer, signature.integrity, signature.authority, signature.later_changes)
```

- **Preview**: the PDF with the stamp in its place and a word across it saying it is not signed. It carries the original untouched, and `sign_preview` signs that original only if the preview is still the one that was made, with the same signature. `sign` does it in one step, for a system with its own approval.
- **The stamp**: a QR code beside the signer's name as the certificate writes it, and the reason and the place only if they are given. The code reads as the same words, the instant with its offset and the certificate's issuer. It is there to be read, not to prove anything: the proof is the signature inside the file. `qr=False` leaves the words alone, with the instant among them, and so does a place too small for a code that reads. It is as wide as its words need, up to 55 mm, and goes to the last page's lower right corner, above any other, or to the `page`, `x_mm`, `y_mm` and `width_mm` asked for, measured on the page as it is seen. `visible=False` leaves it out.
- **Its words**: `language` takes one of `stamp_languages()`; `words=StampWords(...)` writes them in any other. Its font has the Latin, Greek and Cyrillic letters; `font` names a file for another script, such as Chinese. Scripts whose letters join or change order (Arabic, Hebrew, those of India and others) are refused with that reason, and sign with no stamp.
- **Fields**: a signature field the document came with is signed in its own place with `field="Client"`; `open_fields` lists those left.
- **Timestamp**: `timestamps=TimestampAuthority("https://...")` asks an RFC 3161 service for the proof of when it was signed. If it does not answer, nothing is signed.
- **What is refused**: a certificate out of date, a PDF whose author certified it against that change, one whose restrictions ask for the owner's `password`, an XFA form and a damaged file, each with its reason.
- **Verification**: `integrity` says whether the document is what was signed (`intact`, `altered`, or `unsupported` for a format or an algorithm this does not check). `authority` is another matter: `trusted` when the certificate goes up to one of the certificates in `trusted`, of any country, and `unknown` otherwise. `later_changes` tells what was added after a signature: more `signatures`, `form_fields`, `annotations`, `tags` for assistive readers, or `content`. A signature with its later changes is still `intact`, so look at both. `covers_document` is the one certainty that nothing at all was added; `later_changes` is what this library makes of an addition, and another reader may show it otherwise. `in_force` stands on what is proven: the certificate's days when a trusted timestamp says it was signed or, with none, today; `detail` says when only the signer's own clock vouches for an earlier day. Whether a certificate was revoked is not asked: the answer comes from the file alone.
- **Who signed**: `signer.identifications` lists the documents to compare with the ones the text gives, each with its `kind` (`identity_card`, `passport`, `tax_number`, `vat_number`...), its `country` and its `number`. They are read from the certificate as ETSI EN 319 412-1 writes them (`IDCBE-590082394654`) and from the fields some authorities keep of their own, such as Ecuador's; none is guessed. Any other number written beside the name goes in `subject_serial`, since many authorities put one of their own there. `organization` is left out when it is the one that issued the certificate, which many write in everyone's.

---

## Claude Code plugin

```
/plugin install eqinvoice --marketplace jahirxtrap/eqinvoice
```

Or add the marketplace once and install it from there:

```bash
claude plugin marketplace add jahirxtrap/eqinvoice
claude plugin install eqinvoice@eqinvoice
```

On enabling it, Claude Code asks for the .p12 signature and its password, which goes to the system's secure storage. The book folder is only for issuing vouchers in Ecuador, and a timestamping authority only for who has one; both can stay blank. The plugin starts the [MCP server](https://github.com/jahirxtrap/eqinvoice#mcp-server) as a single binary: the first start fetches the one for your system from the version's release and checks it against its `SHA256SUMS`, and later ones are immediate. It needs [uv](https://docs.astral.sh/uv/), which runs that launcher. Its tools show up as `mcp__plugin_eqinvoice_eqinvoice__*`.

## MCP server

`eqinvoice-mcp` serves one issuer over stdio. It keeps everything in a folder, the book, and signs with the issuer's .p12. To sign PDFs alone it takes the .p12 and no book. Without the plugin, register it by hand:

```bash
claude mcp add --scope user eqinvoice \
  -e EQINVOICE_BOOK=/path/to/book \
  -e EQINVOICE_P12=/path/to/signature.p12 \
  -e EQINVOICE_P12_PASSWORD=... \
  -- uvx --from "eqinvoice[mcp]" eqinvoice-mcp
```

- **Issuer**: `configure_issuer` takes a RUC, the environment (`test` or `production`), the establishment (its head office if none is given) and the emission point. The legal name, the address, the accounting duty, the RIMPE regime and the establishment's trade name come from the SRI's registry. A withholding agent or a special taxpayer adds its resolution number, which the registry does not publish, and the RUC of the invoicing system's provider can go on every voucher.
- **Parties**: `register_client` keeps a buyer, supplier, carrier or withheld party with its email and, for settlements, its address. A RUC is named as the registry holds it; a cédula, a passport or a foreign tax number brings its name.
- **Drafts first**: every voucher starts as a draft with the voucher it would become and a printed preview (a PDF). Nothing reaches the SRI until the draft is issued. Credit and debit notes go against an authorized invoice of the book, and a guide's recipient can name one as what it carries. Drafts kept by 1.1 still read and issue.
- **Additional information**: every draft takes `extra`, its own fields by name and value, such as an order number. `keep_extra_field` keeps in the book the ones that repeat, such as a phone, how to pay or the legend the SRI asks of a large taxpayer, and the vouchers that carry each: every kind, or only some, so that how to pay stays out of a credit note. They go on the drafts made from then on, and a draft's own field takes the place of the book's of the same name. What was approved in the preview is what is issued.
- **Issuing**: `issue_draft` numbers the draft, signs it, sends it and files it as the SRI leaves it: `authorized` (with its record and its printed copy), `refused` (with the SRI's messages) or `pending`, which `check_voucher` asks for again.
- **Numbering**: each environment, kind, establishment and point numbers its own series, and a number is taken for good once a voucher is signed with it.
- **A number already taken**: when the SRI already has a number under another access key, `issue_draft` and `check_voucher` move the voucher to the book's next free number, sign it again and send it, up to 10 times; the book keeps each taken number with the SRI's word (`taken.json`), and the voucher's `renumbered` line says which numbers it passed over. Past that, nothing goes out and the draft stays.
- **PDF documents**: `preview_pdf_signature` saves `deal-preview.pdf` beside `deal.pdf` and signs nothing. Once the user approves it, `sign_pdf` signs that preview into `deal-signed.pdf` and removes it. No file of yours is ever written over: the original stays as it was, and a taken name gets a number. `verify_pdf` reads any signed PDF and needs no signature of one's own.

<details>
<summary><b>Tools</b></summary>

| Tool | What it does |
|---|---|
| `look_up_taxpayer` | A RUC as the SRI's registry holds it |
| `configure_issuer` | Who issues, from which establishment and point, in which environment |
| `show_issuer` | The issuer as it is configured |
| `register_client`, `list_clients`, `forget_client` | The parties in the book |
| `keep_extra_field`, `list_extra_fields`, `forget_extra_field` | The fields the book adds to the additional information of new drafts |
| `draft_invoice` | An invoice for a client, with its printed preview |
| `draft_credit_note` | A credit note against an authorized invoice, whole or by lines |
| `draft_debit_note` | A debit note charging more on an authorized invoice |
| `draft_purchase_settlement` | A purchase settlement for a supplier who issues no vouchers |
| `draft_remission_guide` | A remission guide for goods on the road, to its recipients |
| `draft_withholding` | A withholding over the purchases it stands on, by income tax, IVA or ISD |
| `list_drafts`, `discard_draft` | The drafts waiting to be issued |
| `issue_draft` | The approved draft numbered, signed and sent to the SRI, renumbered when the SRI already has its number |
| `list_vouchers` | Every voucher numbered in the current environment |
| `check_voucher` | A pending voucher sent again and asked for |
| `summarize_sales` | A period's authorized sales per IVA rate, ready for the IVA declaration, and the vouchers still pending in it |
| `preview_pdf_signature` | A PDF as it will look signed, for the user to approve |
| `sign_pdf` | The PDF of an approved preview, signed in a new file |
| `verify_pdf` | Whose signatures a PDF has, whether it is still what they signed and what changed since |

</details>

<details>
<summary><b>The book</b></summary>

| Path | What it holds |
|---|---|
| `profile.json` | The issuer, its establishment and point, and the environment |
| `extra.json` | The fields every new draft of their kinds carries |
| `clients/<identification>.json` | One party each |
| `drafts/<id>.json`, `drafts/<id>.pdf` | A draft and its printed preview |
| `vouchers/<environment>/<kind>/<number>/` | `signed.xml`, then `authorized.xml` and `printed.pdf`, or `refused.json`; `replaced.json` lists the taken numbers it passed over, and a number the SRI already had keeps only `taken.json` |
| `brand/` | The logo of the printed copies: `mark.svg`, `name.svg` and a `.ttf`, or `logo.png`. An optional `lockup.json` (`{"name_size": 0.76}`) sizes the name or the gap for this brand |

</details>

<details>
<summary><b>Environment variables</b></summary>

| Variable | What it does |
|---|---|
| `EQINVOICE_P12` | The .p12 signature, the issuer's own for vouchers |
| `EQINVOICE_P12_PASSWORD` | Its password |
| `EQINVOICE_BOOK` | The folder the server keeps the book in; only the vouchers need it |
| `EQINVOICE_TSA` | Optional: the address of an RFC 3161 timestamping authority for the PDFs signed, as in `https://user:password@tsa.example` when it asks for them |

</details>

---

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

The library is the crate `crates/eqinvoice`, the MCP server `crates/mcp` and the Python module
`crates/python`. Two scripts drive the live services:

```bash
EQINVOICE_P12=signature.p12 EQINVOICE_P12_PASSWORD=... \
  .venv/bin/python scripts/smoke_sri.py setup.json out [kind ... | lote]
.venv/bin/python scripts/smoke_registry.py 1791234567001
```

- **`smoke_sri.py`**: a real round trip against the SRI's test environment. It signs each kind asked for (an `invoice` of $1.00 to a final consumer when none is), sends it, waits for the authorization, reads it back and prints both layouts; `lote` sends two invoices at once. It pauses between calls so as not to flood the SRI. `setup.json` holds `issuer` (the `Issuer` fields), `establishment`, `point` and `establishment_address`; the other kinds also take `party`, `supplier` and `carrier` (`kind`, `identification`, `name`, `address`), `plate`, `purchase` (the number of a purchase to withhold on) and `invoice` (an authorized invoice's `number`, `issued_on` and `access_key`). Use an emission point no other system numbers with.
- **`smoke_registry.py`**: a RUC looked up in the SRI's live registry, with its establishments and the issuer it would be.

A tag (`2.0.0`) publishes the wheels of every system to PyPI, taking what an earlier run built of its commit or building it, and opens the release with `CHANGELOG.md`, the server's binaries and their `SHA256SUMS`. The version lives in `Cargo.toml` and, the same, in the plugin's manifest and its marketplace entry; `tests/test_plugin.py` keeps them in agreement.

## License

MIT, see [LICENSE](https://github.com/jahirxtrap/eqinvoice/blob/master/LICENSE). The stamps' font, Noto Sans, keeps its own (OFL), beside it in `crates/eqinvoice/fonts`. The test fixtures keep their own licenses beside them: the Plus Jakarta Sans font (OFL) and the signed examples of [ec-sri-invoice-signer](https://github.com/bryancalisto/ec-sri-invoice-signer) (MIT).