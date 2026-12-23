use jiff::civil::Date;
use rust_decimal::Decimal;

use crate::amount::{exact, money, plain};
use crate::errors::{Result, invalid};
use crate::model::{
    AnyVoucher, Buyer, BuyerKind, GuideItem, Issuer, Line, Payment, Recipient, Reference,
    RemissionGuide, SupportDocument, TaxGroup, Voucher, VoucherKind, Withholding, sequential_code,
};
use crate::protocol::{
    ABROAD_PAYMENT, CURRENCY_NAME, DATE_FORMAT, EMAIL_FIELD, FISCAL_PERIOD_FORMAT, LOCAL_PAYMENT,
    MOST_EXTRA_CHARACTERS, MOST_EXTRA_FIELDS, NO, NORMAL_EMISSION, POPULAR_BUSINESS_LEGEND,
    RIMPE_LEGEND, RIMPE_TAG, SYSTEM_PROVIDER_FIELD, VAT_TAX, VOUCHER_ID, YES, party_shown,
};
use crate::xml::Element;

pub(crate) fn day(on: Date) -> String {
    on.strftime(DATE_FORMAT).to_string()
}

pub(crate) fn fiscal_period(on: Date) -> String {
    on.strftime(FISCAL_PERIOD_FORMAT).to_string()
}

fn yes(flag: bool) -> &'static str {
    if flag { YES } else { NO }
}

/// The legend the SRI asks a RIMPE taxpayer to carry.
pub fn rimpe_legend() -> &'static str {
    RIMPE_LEGEND
}

/// The regime's legend an issuer carries, if any.
pub fn issuer_legend(issuer: &Issuer) -> Option<&'static str> {
    if issuer.popular_business {
        return Some(POPULAR_BUSINESS_LEGEND);
    }
    issuer.rimpe.then_some(RIMPE_LEGEND)
}

/// A voucher's name, identification and code of its party, whom only an invoice leaves unnamed.
fn named(party: &Buyer, kind: VoucherKind) -> Result<(&str, &str, &'static str)> {
    if party.kind == BuyerKind::FinalConsumer && kind != VoucherKind::Invoice {
        return Err(invalid(format!("Only an invoice goes to a final consumer, not a {kind}")));
    }
    let (name, identification) =
        party_shown(party.kind, party.name.as_deref(), party.identification.as_deref());
    Ok((name, identification, party.kind.sri_code()))
}

fn issuer_info(voucher: &AnyVoucher, issuer: &Issuer) -> Element {
    let numbered = voucher.numbered();
    let mut info = Element::new("infoTributaria");
    info.add("ambiente", numbered.environment.sri_code());
    info.add("tipoEmision", NORMAL_EMISSION);
    info.add("razonSocial", &issuer.legal_name);
    info.add_some("nombreComercial", issuer.trade_name.as_deref());
    info.add("ruc", &issuer.ruc);
    info.add("claveAcceso", &numbered.access_key);
    info.add("codDoc", numbered.kind.document_code());
    info.add("estab", &numbered.establishment);
    info.add("ptoEmi", &numbered.point);
    info.add("secuencial", sequential_code(numbered.sequential));
    info.add("dirMatriz", &issuer.head_office_address);
    info.add_some("agenteRetencion", issuer.withholding_agent.as_deref());
    info.add_some(RIMPE_TAG, issuer_legend(issuer));
    info
}

/// The voucher's own info, opened with its day and its establishment.
fn opened(voucher: &crate::model::Numbered) -> Element {
    let mut info = Element::new(voucher.kind.facts().info);
    info.add("fechaEmision", day(voucher.issued_on));
    info.add("dirEstablecimiento", &voucher.establishment_address);
    info
}

fn add_party(info: &mut Element, voucher: &Voucher) -> Result<()> {
    let kind = voucher.numbered.kind;
    let suffix = kind.facts().party.unwrap_or_default();
    let (name, identification, code) = named(&voucher.buyer, kind)?;
    info.add(&format!("tipoIdentificacion{suffix}"), code);
    info.add(&format!("razonSocial{suffix}"), name);
    info.add(&format!("identificacion{suffix}"), identification);
    if !kind.is_note() {
        info.add_some(&format!("direccion{suffix}"), voucher.buyer.address.as_deref());
    }
    Ok(())
}

fn add_duties(info: &mut Element, issuer: &Issuer) {
    info.add_some("contribuyenteEspecial", issuer.special_taxpayer.as_deref());
    info.add("obligadoContabilidad", yes(issuer.keeps_accounts));
}

fn tax(tag: &str, code: &str, rate: Option<Decimal>, base: Decimal, vat: Decimal) -> Element {
    let mut tax = Element::new(tag);
    tax.add("codigo", VAT_TAX);
    tax.add("codigoPorcentaje", code);
    tax.add_some("tarifa", rate.map(money).as_deref());
    tax.add("baseImponible", money(base));
    tax.add("valor", money(vat));
    tax
}

fn total_taxes(groups: &[TaxGroup]) -> Element {
    Element::new("totalConImpuestos").holding(
        groups.iter().map(|group| tax("totalImpuesto", &group.code, None, group.base, group.vat)),
    )
}

fn add_payments(parent: &mut Element, payments: &[Payment]) {
    if payments.is_empty() {
        return;
    }
    parent.push(Element::new("pagos").holding(payments.iter().map(|payment| {
        let mut paid = Element::new("pago");
        paid.add("formaPago", payment.form.code());
        paid.add("total", money(payment.amount));
        paid
    })));
}

fn sale_info(voucher: &Voucher, issuer: &Issuer) -> Result<Element> {
    let mut info = opened(&voucher.numbered);
    add_duties(&mut info, issuer);
    add_party(&mut info, voucher)?;
    info.add("totalSinImpuestos", money(voucher.subtotal()));
    info.add("totalDescuento", money(voucher.discount()));
    info.push(total_taxes(&voucher.tax_groups()));
    if voucher.numbered.kind == VoucherKind::Invoice {
        info.add("propina", money(Decimal::ZERO));
    }
    info.add("importeTotal", money(voucher.total()));
    info.add("moneda", CURRENCY_NAME);
    add_payments(&mut info, &voucher.payment_forms());
    Ok(info)
}

fn note_info(voucher: &Voucher, issuer: &Issuer) -> Result<Element> {
    let kind = voucher.numbered.kind;
    let modified = voucher
        .modified
        .as_ref()
        .ok_or_else(|| invalid(format!("A {kind} names the invoice it modifies")))?;
    let mut info = opened(&voucher.numbered);
    add_party(&mut info, voucher)?;
    add_duties(&mut info, issuer);
    info.add("codDocModificado", VoucherKind::Invoice.document_code());
    info.add("numDocModificado", &modified.number);
    info.add("fechaEmisionDocSustento", day(modified.issued_on));
    info.add("totalSinImpuestos", money(voucher.subtotal()));
    let groups = voucher.tax_groups();
    if kind == VoucherKind::CreditNote {
        info.add("valorModificacion", money(voucher.total()));
        info.add("moneda", CURRENCY_NAME);
        info.push(total_taxes(&groups));
        info.add("motivo", &modified.reason);
        return Ok(info);
    }
    info.push(
        Element::new("impuestos").holding(
            groups
                .iter()
                .map(|group| tax("impuesto", &group.code, Some(group.rate), group.base, group.vat)),
        ),
    );
    info.add("valorTotal", money(voucher.total()));
    add_payments(&mut info, &voucher.payment_forms());
    Ok(info)
}

fn line_detail(line: &Line, code_tag: &str) -> Element {
    let mut detail = Element::new("detalle");
    detail.add(code_tag, &line.code);
    detail.add("descripcion", &line.description);
    detail.add("cantidad", exact(line.quantity));
    detail.add("precioUnitario", exact(line.unit_price));
    detail.add("descuento", money(line.discount));
    detail.add("precioTotalSinImpuesto", money(line.subtotal));
    let rate = Some(line.rate_percentage);
    detail.push(Element::new("impuestos").holding([tax(
        "impuesto",
        &line.rate_code,
        rate,
        line.subtotal,
        line.vat,
    )]));
    detail
}

fn line_details(voucher: &Voucher, code_tag: &str) -> Element {
    Element::new("detalles").holding(voucher.lines.iter().map(|line| line_detail(line, code_tag)))
}

fn charges(voucher: &Voucher) -> Element {
    Element::new("motivos").holding(voucher.lines.iter().map(|line| {
        let mut reason = Element::new("motivo");
        reason.add("razon", &line.description);
        reason.add("valor", money(line.subtotal));
        reason
    }))
}

fn add_supporting(parent: &mut Element, reference: &Reference) {
    parent.add("codDocSustento", &reference.document_code);
    parent.add("numDocSustento", &reference.number);
    parent.add_some("numAutDocSustento", reference.authorization.as_deref());
    parent.add("fechaEmisionDocSustento", day(reference.issued_on));
}

fn guide_info(guide: &RemissionGuide, issuer: &Issuer) -> Result<Element> {
    let (name, identification, code) = named(&guide.carrier, guide.numbered.kind)?;
    let mut info = Element::new(guide.numbered.kind.facts().info);
    info.add_some("dirEstablecimiento", Some(&guide.numbered.establishment_address));
    info.add("dirPartida", &guide.departure);
    info.add("razonSocialTransportista", name);
    info.add("tipoIdentificacionTransportista", code);
    info.add("rucTransportista", identification);
    info.add("obligadoContabilidad", yes(issuer.keeps_accounts));
    info.add_some("contribuyenteEspecial", issuer.special_taxpayer.as_deref());
    info.add("fechaIniTransporte", day(guide.starts_on));
    info.add("fechaFinTransporte", day(guide.ends_on));
    info.add("placa", &guide.plate);
    Ok(info)
}

fn item_detail(item: &GuideItem) -> Element {
    let mut detail = Element::new("detalle");
    detail.add_some("codigoInterno", item.code.as_deref());
    detail.add_some("codigoAdicional", item.extra_code.as_deref());
    detail.add("descripcion", &item.description);
    detail.add("cantidad", exact(item.quantity));
    if !item.details.is_empty() {
        detail.push(Element::new("detallesAdicionales").holding(item.details.iter().map(
            |(name, value)| Element::new("detAdicional").with("nombre", name).with("valor", value),
        )));
    }
    detail
}

fn recipient_detail(recipient: &Recipient) -> Element {
    let mut held = Element::new("destinatario");
    held.add("identificacionDestinatario", &recipient.identification);
    held.add("razonSocialDestinatario", &recipient.name);
    held.add("dirDestinatario", &recipient.address);
    held.add("motivoTraslado", &recipient.reason);
    held.add_some("docAduaneroUnico", recipient.customs_document.as_deref());
    held.add_some("codEstabDestino", recipient.destination.as_deref());
    held.add_some("ruta", recipient.route.as_deref());
    if let Some(reference) = &recipient.supporting {
        add_supporting(&mut held, reference);
    }
    held.push(Element::new("detalles").holding(recipient.items.iter().map(item_detail)));
    held
}

fn withholding_info(held: &Withholding, issuer: &Issuer) -> Result<Element> {
    let (name, identification, code) = named(&held.subject, held.numbered.kind)?;
    let mut info = opened(&held.numbered);
    add_duties(&mut info, issuer);
    info.add("tipoIdentificacionSujetoRetenido", code);
    info.add_some("tipoSujetoRetenido", held.subject_type.map(|subject| subject.code()));
    info.add("parteRel", yes(held.related_party));
    info.add("razonSocialSujetoRetenido", name);
    info.add("identificacionSujetoRetenido", identification);
    info.add("periodoFiscal", fiscal_period(held.fiscal_period));
    Ok(info)
}

fn support_detail(document: &SupportDocument) -> Element {
    let reference = &document.document;
    let mut support = Element::new("docSustento");
    support.add("codSustento", &document.support_code);
    support.add("codDocSustento", &reference.document_code);
    support.add("numDocSustento", reference.number.replace('-', ""));
    support.add("fechaEmisionDocSustento", day(reference.issued_on));
    support.add_some("fechaRegistroContable", document.registered_on.map(day).as_deref());
    support.add_some("numAutDocSustento", reference.authorization.as_deref());
    match &document.abroad {
        None => support.add("pagoLocExt", LOCAL_PAYMENT),
        Some(abroad) => {
            support.add("pagoLocExt", ABROAD_PAYMENT);
            support.add("tipoRegi", &abroad.regime);
            support.add("paisEfecPago", &abroad.country);
            support.add("aplicConvDobTrib", yes(abroad.double_taxation));
            support.add("pagExtSujRetNorLeg", yes(abroad.withheld_by_law));
            support.add("pagoRegFis", yes(abroad.preferential));
        }
    }
    support.add("totalSinImpuestos", money(document.subtotal()));
    support.add("importeTotal", money(document.total()));
    support.push(Element::new("impuestosDocSustento").holding(document.taxes.iter().map(
        |group| {
            let mut tax = Element::new("impuestoDocSustento");
            tax.add("codImpuestoDocSustento", VAT_TAX);
            tax.add("codigoPorcentaje", &group.code);
            tax.add("baseImponible", money(group.base));
            tax.add("tarifa", money(group.rate));
            tax.add("valorImpuesto", money(group.vat));
            tax
        },
    )));
    support.push(Element::new("retenciones").holding(document.retentions.iter().map(
        |retention| {
            let mut withheld = Element::new("retencion");
            withheld.add("codigo", retention.tax.code());
            withheld.add("codigoRetencion", &retention.code);
            withheld.add("baseImponible", money(retention.base));
            withheld.add("porcentajeRetener", plain(retention.percentage));
            withheld.add("valorRetenido", money(retention.withheld));
            withheld
        },
    )));
    add_payments(&mut support, &document.payment_forms());
    support
}

/// An extra field refused when its name or its value is empty or longer than the SRI takes.
pub fn check_extra_field(name: &str, value: &str) -> Result<()> {
    for (part, written) in [("name", name), ("value", value)] {
        let length = written.chars().count();
        if !(1..=MOST_EXTRA_CHARACTERS).contains(&length) {
            return Err(invalid(format!(
                "The {part} of the extra field '{name}' has {length} characters; the SRI takes \
                 from 1 to {MOST_EXTRA_CHARACTERS}"
            )));
        }
    }
    Ok(())
}

/// The extra fields a voucher carries: its party's email, its own and its system's provider.
fn extra_info(voucher: &AnyVoucher, issuer: &Issuer) -> Result<Option<Element>> {
    let given = |name: &str, value: &Option<String>| {
        let value = value.clone().filter(|value| !value.is_empty())?;
        Some((name.to_owned(), value))
    };
    let fields: Vec<_> = given(EMAIL_FIELD, &voucher.party().email)
        .into_iter()
        .chain(voucher.extra().iter().cloned())
        .chain(given(SYSTEM_PROVIDER_FIELD, &issuer.system_provider_ruc))
        .collect();
    fields.iter().try_for_each(|(name, value)| check_extra_field(name, value))?;
    if fields.len() > MOST_EXTRA_FIELDS {
        return Err(invalid(format!(
            "The voucher carries {} extra fields, its party's email and its system provider's RUC \
             included; the SRI takes {MOST_EXTRA_FIELDS}",
            fields.len()
        )));
    }
    Ok((!fields.is_empty()).then(|| {
        Element::new("infoAdicional").holding(
            fields
                .into_iter()
                .map(|(name, value)| Element::leaf("campoAdicional", value).with("nombre", name)),
        )
    }))
}

pub(crate) fn built(voucher: &AnyVoucher, issuer: &Issuer) -> Result<Element> {
    let kind = voucher.kind();
    let facts = kind.facts();
    let body = match (voucher, kind) {
        (AnyVoucher::RemissionGuide(guide), VoucherKind::RemissionGuide) => [
            guide_info(guide, issuer)?,
            Element::new("destinatarios").holding(guide.recipients.iter().map(recipient_detail)),
        ],
        (AnyVoucher::Withholding(held), VoucherKind::Withholding) => [
            withholding_info(held, issuer)?,
            Element::new("docsSustento").holding(held.documents.iter().map(support_detail)),
        ],
        (AnyVoucher::Voucher(held), VoucherKind::DebitNote) => {
            [note_info(held, issuer)?, charges(held)]
        }
        (AnyVoucher::Voucher(held), _) => match facts.code_tag {
            Some(tag) if kind.is_note() => [note_info(held, issuer)?, line_details(held, tag)],
            Some(tag) => [sale_info(held, issuer)?, line_details(held, tag)],
            None => return Err(misplaced("Voucher", kind)),
        },
        (AnyVoucher::RemissionGuide(_), _) => return Err(misplaced("RemissionGuide", kind)),
        (AnyVoucher::Withholding(_), _) => return Err(misplaced("Withholding", kind)),
    };
    Ok(Element::new(facts.root)
        .with("id", VOUCHER_ID)
        .with("version", facts.schema.version())
        .holding([issuer_info(voucher, issuer)])
        .holding(body)
        .holding(extra_info(voucher, issuer)?))
}

fn misplaced(shape: &str, kind: VoucherKind) -> crate::errors::Error {
    invalid(format!("A {shape} cannot be a {kind}"))
}

/// The voucher as the SRI's unsigned XML.
pub fn build(voucher: &AnyVoucher, issuer: &Issuer) -> Result<Vec<u8>> {
    Ok(built(voucher, issuer)?.document()?.into_bytes())
}
