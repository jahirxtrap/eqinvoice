use std::str::FromStr;

use indexmap::IndexMap;
use jiff::civil::Date;
use rust_decimal::Decimal;

use crate::amount::{admitted, cents};
use crate::errors::{Result, invalid};
use crate::model::{
    Abroad, AnyVoucher, Buyer, BuyerKind, Environment, GuideItem, Issued, Issuer, Line, Modified,
    Numbered, Payment, PaymentForm, Recipient, Reference, RemissionGuide, Retention, RetentionTax,
    SubjectType, SupportDocument, TaxGroup, Voucher, VoucherKind, Withholding,
};
use crate::protocol::{
    ABROAD_PAYMENT, ACCESS_KEY_DATE, DATE_FORMAT, EMAIL_FIELD, ICE_TAX, IRBPNR_TAX,
    POPULAR_BUSINESS_LEGEND, RIMPE_TAG, SYSTEM_PROVIDER_FIELD, YES, ZERO_VAT_RATE,
};
use crate::service::instant;
use crate::xml::Element;

const ACCESS_KEY_DAY: usize = 8;
const SERIES_CODE: usize = 3;
/// How long the reasons of a debit note are matched to its bases before it is refused.
const MOST_STEPS: usize = 1_000_000;

fn some(text: String) -> Option<String> {
    Some(text).filter(|text| !text.is_empty())
}

fn amount(element: &Element, path: &str) -> Result<Decimal> {
    let Some(written) = some(element.text_at(path)) else {
        return Ok(Decimal::ZERO);
    };
    let read = Decimal::from_str(&written)
        .map_err(|_| invalid(format!("'{written}' in {path} is no amount")))?;
    admitted(read)
}

fn date(written: &str, format: &str) -> Result<Date> {
    Date::strptime(format, written).map_err(|_| invalid(format!("'{written}' is no date")))
}

fn day(element: &Element, path: &str) -> Result<Date> {
    date(&element.text_at(path), DATE_FORMAT)
}

fn listed<T>(found: Option<T>, code: &str, table: &str) -> Result<T> {
    found.ok_or_else(|| invalid(format!("{code} is no {table} of the SRI's table")))
}

fn party(info: &Element, suffix: &str, identity: &str, email: Option<String>) -> Buyer {
    let code = info.text_at(&format!("tipoIdentificacion{suffix}"));
    let kind = BuyerKind::from_sri_code(&code).unwrap_or(BuyerKind::FinalConsumer);
    let named = |tag: String| (kind != BuyerKind::FinalConsumer).then(|| info.text_at(&tag));
    Buyer {
        kind,
        identification: named(format!("{identity}{suffix}")),
        name: named(format!("razonSocial{suffix}")),
        email,
        address: some(info.text_at(&format!("direccion{suffix}"))),
    }
}

fn lines(root: &Element, code_tag: &str) -> Result<Vec<Line>> {
    let read = |detail: &Element| {
        Ok(Line {
            code: detail.text_at(code_tag),
            description: detail.text_at("descripcion"),
            quantity: amount(detail, "cantidad")?,
            unit_price: amount(detail, "precioUnitario")?,
            discount: amount(detail, "descuento")?,
            subtotal: amount(detail, "precioTotalSinImpuesto")?,
            vat: amount(detail, "impuestos/impuesto/valor")?,
            rate_code: detail.text_at("impuestos/impuesto/codigoPorcentaje"),
            rate_percentage: amount(detail, "impuestos/impuesto/tarifa")?,
        })
    };
    root.all("detalles/detalle").into_iter().map(read).collect()
}

/// Each amount's base, filling every base exactly; None for one that no base takes.
fn assigned(amounts: &[Decimal], bases: &[Decimal]) -> Option<Vec<Option<usize>>> {
    let untaxed = bases.len();
    let mut left = bases.to_vec();
    let mut wanted: Decimal = bases.iter().sum();
    let mut waiting: Decimal = amounts.iter().sum();
    let mut owners: Vec<usize> = Vec::new();
    let mut next = 0;
    for _ in 0..MOST_STEPS / (untaxed + 1) {
        let amount = amounts.get(owners.len());
        if amount.is_none() && left.iter().all(Decimal::is_zero) {
            return Some(owners.iter().map(|at| (*at < untaxed).then_some(*at)).collect());
        }
        let taker = amount
            .filter(|_| waiting >= wanted)
            .and_then(|amount| (next..=untaxed).find(|at| *at == untaxed || *amount <= left[*at]));
        if let (Some(amount), Some(at)) = (amount, taker) {
            waiting -= amount;
            if at < untaxed {
                left[at] -= amount;
                wanted -= amount;
            }
            owners.push(at);
            next = 0;
        } else {
            let at = owners.pop()?;
            let amount = amounts[owners.len()];
            waiting += amount;
            if at < untaxed {
                left[at] += amount;
                wanted += amount;
            }
            next = at + 1;
        }
    }
    None
}

fn spread(total: Decimal, amounts: &[Decimal]) -> Vec<Decimal> {
    let whole: Decimal = amounts.iter().sum();
    let mut shares: Vec<Decimal> = amounts
        .iter()
        .take(amounts.len().saturating_sub(1))
        .map(|amount| if whole.is_zero() { whole } else { cents(total * amount / whole) })
        .collect();
    shares.push(cents(total - shares.iter().sum::<Decimal>()));
    shares
}

fn group(tax: &Element, vat: &str) -> Result<TaxGroup> {
    Ok(TaxGroup {
        code: tax.text_at("codigoPorcentaje"),
        base: amount(tax, "baseImponible")?,
        vat: amount(tax, vat)?,
        rate: amount(tax, "tarifa")?,
    })
}

/// A debit note's reasons as lines: each takes the rate whose base it fills, else none.
fn charges(root: &Element, info: &Element) -> Result<Vec<Line>> {
    let reasons = root.all("motivos/motivo");
    let values: Vec<_> = reasons.iter().map(|held| amount(held, "valor")).collect::<Result<_>>()?;
    let groups: Vec<_> = info
        .all("impuestos/impuesto")
        .into_iter()
        .map(|tax| group(tax, "valor"))
        .collect::<Result<_>>()?;
    let bases: Vec<_> = groups.iter().map(|group| group.base).collect();
    let owners = assigned(&values, &bases)
        .ok_or_else(|| invalid("The debit note's reasons do not match its taxed bases"))?;
    let mut vats = vec![Decimal::ZERO; values.len()];
    for (index, group) in groups.iter().enumerate() {
        let mine: Vec<_> = (0..owners.len()).filter(|at| owners[*at] == Some(index)).collect();
        let held: Vec<_> = mine.iter().map(|at| values[*at]).collect();
        for (at, vat) in mine.iter().zip(spread(group.vat, &held)) {
            vats[*at] = vat;
        }
    }
    Ok(reasons
        .iter()
        .enumerate()
        .map(|(at, held)| {
            let group = owners[at].map(|owner| &groups[owner]);
            Line {
                code: String::new(),
                description: held.text_at("razon"),
                quantity: Decimal::ONE,
                unit_price: values[at],
                discount: Decimal::ZERO,
                subtotal: values[at],
                vat: vats[at],
                rate_code: group.map_or(ZERO_VAT_RATE.to_owned(), |group| group.code.clone()),
                rate_percentage: group.map_or(Decimal::ZERO, |group| group.rate),
            }
        })
        .collect())
}

fn payments(parent: &Element) -> Result<Vec<Payment>> {
    let read = |paid: &Element| {
        let code = paid.text_at("formaPago");
        Ok(Payment {
            form: listed(PaymentForm::from_code(&code), &code, "PaymentForm")?,
            amount: amount(paid, "total")?,
        })
    };
    parent.all("pagos/pago").into_iter().map(read).collect()
}

fn dashed(number: String) -> String {
    let split = |at: usize| number.is_char_boundary(at) && number.len() >= at;
    if number.contains('-') || !split(SERIES_CODE) || !split(2 * SERIES_CODE) {
        return number;
    }
    let (series, sequential) = number.split_at(2 * SERIES_CODE);
    let (establishment, point) = series.split_at(SERIES_CODE);
    format!("{establishment}-{point}-{sequential}")
}

fn reference(element: &Element) -> Result<Option<Reference>> {
    let Some(document_code) = some(element.text_at("codDocSustento")) else {
        return Ok(None);
    };
    Ok(Some(Reference {
        document_code,
        number: dashed(element.text_at("numDocSustento")),
        issued_on: day(element, "fechaEmisionDocSustento")?,
        authorization: some(element.text_at("numAutDocSustento")),
    }))
}

struct Parts<'a> {
    kind: VoucherKind,
    root: &'a Element,
    tributary: &'a Element,
    info: &'a Element,
    extra: IndexMap<String, String>,
}

impl<'a> Parts<'a> {
    fn of(root: &'a Element) -> Result<Self> {
        let kind = VoucherKind::ALL.iter().copied().find(|kind| kind.facts().root == root.tag);
        let found = kind.and_then(|kind| {
            Some((kind, root.find("infoTributaria")?, root.find(kind.facts().info)?))
        });
        let (kind, tributary, info) =
            found.ok_or_else(|| invalid("The document holds no voucher of the SRI's"))?;
        let extra = root
            .all("infoAdicional/campoAdicional")
            .into_iter()
            .map(|field| (field.attribute("nombre").unwrap_or_default().to_owned(), field.text()))
            .collect();
        Ok(Self { kind, root, tributary, info, extra })
    }

    fn email(&self) -> Option<String> {
        self.extra.get(EMAIL_FIELD).cloned()
    }

    fn own_extra(&self) -> Vec<(String, String)> {
        let own = |name: &str| name != EMAIL_FIELD && name != SYSTEM_PROVIDER_FIELD;
        self.extra
            .iter()
            .filter(|(name, _)| own(name))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    fn numbered(&self) -> Result<Numbered> {
        let access_key = self.tributary.text_at("claveAcceso");
        let issued_on = match some(self.info.text_at("fechaEmision")) {
            Some(written) => date(&written, DATE_FORMAT)?,
            None => date(access_key.get(..ACCESS_KEY_DAY).unwrap_or_default(), ACCESS_KEY_DATE)?,
        };
        let written = self.tributary.text_at("secuencial");
        let sequential = match some(written) {
            None => 0,
            Some(written) => {
                written.parse().map_err(|_| invalid(format!("'{written}' is no sequential")))?
            }
        };
        Ok(Numbered {
            kind: self.kind,
            environment: Environment::from_sri_code(&self.tributary.text_at("ambiente"))
                .unwrap_or(Environment::Test),
            access_key,
            establishment: self.tributary.text_at("estab"),
            point: self.tributary.text_at("ptoEmi"),
            sequential,
            establishment_address: self.info.text_at("dirEstablecimiento"),
            issued_on,
        })
    }

    fn priced(&self) -> Result<Voucher> {
        let facts = self.kind.facts();
        let modified = self
            .kind
            .is_note()
            .then(|| {
                Ok(Modified {
                    number: self.info.text_at("numDocModificado"),
                    issued_on: day(self.info, "fechaEmisionDocSustento")?,
                    reason: self.info.text_at("motivo"),
                })
            })
            .transpose()?;
        Ok(Voucher {
            numbered: self.numbered()?,
            buyer: party(
                self.info,
                facts.party.unwrap_or_default(),
                "identificacion",
                self.email(),
            ),
            lines: match facts.code_tag {
                Some(tag) => lines(self.root, tag)?,
                None => charges(self.root, self.info)?,
            },
            payments: payments(self.info)?,
            modified,
            extra: self.own_extra(),
        })
    }

    fn guide(&self) -> Result<RemissionGuide> {
        let recipients = self.root.all("destinatarios/destinatario");
        Ok(RemissionGuide {
            numbered: self.numbered()?,
            carrier: party(self.info, "Transportista", "ruc", self.email()),
            plate: self.info.text_at("placa"),
            departure: self.info.text_at("dirPartida"),
            starts_on: day(self.info, "fechaIniTransporte")?,
            ends_on: day(self.info, "fechaFinTransporte")?,
            recipients: recipients.into_iter().map(recipient).collect::<Result<_>>()?,
            extra: self.own_extra(),
        })
    }

    fn withholding(&self) -> Result<Withholding> {
        let supports = self.root.all("docsSustento/docSustento");
        let documents: Vec<_> = supports.into_iter().map(support).collect::<Result<_>>()?;
        let subject_type = some(self.info.text_at("tipoSujetoRetenido"));
        let period = self.info.text_at("periodoFiscal");
        Ok(Withholding {
            numbered: self.numbered()?,
            subject: party(
                self.info,
                self.kind.facts().party.unwrap_or_default(),
                "identificacion",
                self.email(),
            ),
            fiscal_period: date(&format!("01/{period}"), DATE_FORMAT)?,
            documents: if documents.is_empty() { legacy_documents(self.root)? } else { documents },
            related_party: self.info.text_at("parteRel") == YES,
            subject_type: subject_type
                .map(|code| listed(SubjectType::from_code(&code), &code, "SubjectType"))
                .transpose()?,
            extra: self.own_extra(),
        })
    }

    fn voucher(&self) -> Result<AnyVoucher> {
        Ok(match self.kind {
            VoucherKind::RemissionGuide => self.guide()?.into(),
            VoucherKind::Withholding => self.withholding()?.into(),
            _ => self.priced()?.into(),
        })
    }

    fn issuer(&self) -> Issuer {
        let legend = self.tributary.text_at(RIMPE_TAG);
        Issuer {
            legal_name: self.tributary.text_at("razonSocial"),
            ruc: self.tributary.text_at("ruc"),
            head_office_address: self.tributary.text_at("dirMatriz"),
            keeps_accounts: self.info.text_at("obligadoContabilidad") == YES,
            trade_name: some(self.tributary.text_at("nombreComercial")),
            special_taxpayer: some(self.info.text_at("contribuyenteEspecial")),
            withholding_agent: some(self.tributary.text_at("agenteRetencion")),
            rimpe: !legend.is_empty(),
            system_provider_ruc: self.extra.get(SYSTEM_PROVIDER_FIELD).cloned(),
            popular_business: legend == POPULAR_BUSINESS_LEGEND,
        }
    }

    fn other_tax(&self, code: &str) -> Result<Decimal> {
        let Some(path) = self.kind.facts().tax_totals else {
            return Ok(Decimal::ZERO);
        };
        self.info
            .all(path)
            .into_iter()
            .filter(|tax| tax.text_at("codigo") == code)
            .map(|tax| amount(tax, "valor"))
            .sum()
    }
}

fn item(detail: &Element) -> Result<GuideItem> {
    Ok(GuideItem {
        description: detail.text_at("descripcion"),
        quantity: amount(detail, "cantidad")?,
        code: some(detail.text_at("codigoInterno")),
        extra_code: some(detail.text_at("codigoAdicional")),
        details: detail
            .all("detallesAdicionales/detAdicional")
            .into_iter()
            .map(|extra| {
                let of = |name| extra.attribute(name).unwrap_or_default().to_owned();
                (of("nombre"), of("valor"))
            })
            .collect(),
    })
}

fn recipient(held: &Element) -> Result<Recipient> {
    let items = held.all("detalles/detalle");
    Ok(Recipient {
        identification: held.text_at("identificacionDestinatario"),
        name: held.text_at("razonSocialDestinatario"),
        address: held.text_at("dirDestinatario"),
        reason: held.text_at("motivoTraslado"),
        items: items.into_iter().map(item).collect::<Result<_>>()?,
        route: some(held.text_at("ruta")),
        destination: some(held.text_at("codEstabDestino")),
        customs_document: some(held.text_at("docAduaneroUnico")),
        supporting: reference(held)?,
    })
}

fn retention(held: &Element) -> Result<Retention> {
    let code = held.text_at("codigo");
    Ok(Retention {
        tax: listed(RetentionTax::from_code(&code), &code, "RetentionTax")?,
        code: held.text_at("codigoRetencion"),
        base: amount(held, "baseImponible")?,
        percentage: amount(held, "porcentajeRetener")?,
        withheld: amount(held, "valorRetenido")?,
    })
}

fn named_document(element: &Element) -> Result<Reference> {
    reference(element)?.ok_or_else(|| invalid("A withholding's support document names no document"))
}

/// A 1.0.0 withholding's retentions, gathered by the document each one names.
fn legacy_documents(root: &Element) -> Result<Vec<SupportDocument>> {
    let mut gathered: IndexMap<Reference, Vec<Retention>> = IndexMap::new();
    for held in root.all("impuestos/impuesto") {
        gathered.entry(named_document(held)?).or_default().push(retention(held)?);
    }
    Ok(gathered
        .into_iter()
        .map(|(document, retentions)| SupportDocument {
            support_code: String::new(),
            document,
            taxes: Vec::new(),
            retentions,
            payments: Vec::new(),
            registered_on: None,
            abroad: None,
        })
        .collect())
}

fn support(held: &Element) -> Result<SupportDocument> {
    let taxes = held.all("impuestosDocSustento/impuestoDocSustento");
    let retentions = held.all("retenciones/retencion");
    let registered = some(held.text_at("fechaRegistroContable"));
    let paid_abroad = held.text_at("pagoLocExt") == ABROAD_PAYMENT;
    Ok(SupportDocument {
        support_code: held.text_at("codSustento"),
        document: named_document(held)?,
        taxes: taxes.into_iter().map(|tax| group(tax, "valorImpuesto")).collect::<Result<_>>()?,
        retentions: retentions.into_iter().map(retention).collect::<Result<_>>()?,
        payments: payments(held)?,
        registered_on: registered.map(|written| date(&written, DATE_FORMAT)).transpose()?,
        abroad: paid_abroad.then(|| Abroad {
            regime: held.text_at("tipoRegi"),
            country: held.text_at("paisEfecPago"),
            double_taxation: held.text_at("aplicConvDobTrib") == YES,
            withheld_by_law: held.text_at("pagExtSujRetNorLeg") == YES,
            preferential: held.text_at("pagoRegFis") == YES,
        }),
    })
}

/// The voucher a signed or unsigned document carries.
pub fn read_voucher(document: &[u8]) -> Result<AnyVoucher> {
    Parts::of(&Element::parse_bytes(document)?)?.voucher()
}

/// The voucher an authorization record holds, as the SRI authorized it.
pub fn read(record: &str) -> Result<Issued> {
    let held = Element::parse(record)?;
    let written = some(held.text_at("fechaAutorizacion"))
        .ok_or_else(|| invalid("The record holds no authorized voucher"))?;
    let authorized_at =
        instant(&written).ok_or_else(|| invalid(format!("'{written}' is no instant")))?;
    let document = Element::parse(&held.text_at("comprobante"))?;
    let parts = Parts::of(&document)?;
    let voucher = parts.voucher()?;
    let total = match (&voucher, parts.kind.facts().total_tag) {
        (AnyVoucher::Withholding(held), _) => held.withheld(),
        (_, Some(tag)) => amount(parts.info, tag)?,
        _ => Decimal::ZERO,
    };
    let tip = (parts.kind == VoucherKind::Invoice).then(|| amount(parts.info, "propina"));
    Ok(Issued {
        voucher,
        issuer: parts.issuer(),
        authorized_at,
        authorization_number: held.text_at("numeroAutorizacion"),
        total,
        ice: parts.other_tax(ICE_TAX)?,
        irbpnr: parts.other_tax(IRBPNR_TAX)?,
        tip: tip.transpose()?,
    })
}
