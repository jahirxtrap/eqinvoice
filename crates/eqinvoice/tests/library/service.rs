use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eqinvoice::{
    AnyVoucher, Environment, Error, Message, SimulatedSri, Sri, SriWebServices, TIMEOUT,
    VoucherKind, access_key, batch, read,
};
use roxmltree::Document;

use crate::builders::{ISSUED_ON, RUC, a_key, all, an_invoice, signed, text_at};
use crate::server::Server;

const KEY: &str = "1111111111111111111111111111111111111111111111111";
const SOAP: &str = "http://schemas.xmlsoap.org/soap/envelope/";

fn envelope(service: &str, operation: &str, answer: &str) -> String {
    format!(
        "<soap:Envelope xmlns:soap=\"{SOAP}\"><soap:Body><ns2:{operation}Response \
         xmlns:ns2=\"http://ec.gob.sri.ws.{service}\">{answer}</ns2:{operation}Response>\
         </soap:Body></soap:Envelope>"
    )
}

fn reception(state: &str, vouchers: &str) -> String {
    let answer = format!(
        "<RespuestaRecepcionComprobante><estado>{state}</estado><comprobantes>{vouchers}\
         </comprobantes></RespuestaRecepcionComprobante>"
    );
    envelope("recepcion", "validarComprobante", &answer)
}

fn message(identifier: &str, text: &str, detail: &str) -> String {
    format!(
        "<mensajes><mensaje><identificador>{identifier}</identificador><mensaje>{text}</mensaje>\
         <informacionAdicional>{detail}</informacionAdicional><tipo>ERROR</tipo></mensaje>\
         </mensajes>"
    )
}

fn returned(identifier: &str, text: &str, detail: &str) -> String {
    let messages = message(identifier, text, detail);
    let voucher = format!("<comprobante><claveAcceso>N/A</claveAcceso>{messages}</comprobante>");
    reception("DEVUELTA", &voucher)
}

fn authorization(of: &str, records: &str) -> String {
    let answer = format!(
        "<RespuestaAutorizacion{of}><autorizaciones>{records}</autorizaciones>\
         </RespuestaAutorizacion{of}>"
    );
    envelope("autorizacion", "autorizacionComprobante", &answer)
}

fn a_record(state: &str, document: &str, messages: &str) -> String {
    let document = document.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        "<autorizacion><estado>{state}</estado><fechaAutorizacion>2026-10-27T12:55:15-05:00\
         </fechaAutorizacion><ambiente>PRUEBAS</ambiente><comprobante>{document}</comprobante>\
         {messages}</autorizacion>"
    )
}

fn services(server: &Server) -> SriWebServices {
    SriWebServices::at(&server.host, Environment::Test, TIMEOUT)
}

fn answering(body: impl Into<Vec<u8>>) -> SriWebServices {
    services(&Server::always(200, body))
}

#[test]
fn a_voucher_goes_to_the_reception_service_inside_its_soap_envelope() {
    let server = Server::always(200, reception("RECIBIDA", ""));
    let document = signed(an_invoice());
    assert!(services(&server).send(&document).unwrap().received);
    let asked = &server.asked()[0];
    assert_eq!(asked.target, "/comprobantes-electronicos-ws/RecepcionComprobantesOffline");
    assert_eq!(asked.header("Content-Type"), Some("text/xml; charset=utf-8"));
    assert_eq!(asked.header("SOAPAction"), Some("\"\""));
    let tree = Document::parse(&asked.body).unwrap();
    let carried = all(tree.root_element(), "xml").next().unwrap().text().unwrap();
    assert_eq!(STANDARD.decode(carried).unwrap(), document);
}

#[test]
fn a_returned_voucher_carries_the_sris_messages() {
    let answer = returned("43", "CLAVE ACCESO REGISTRADA", "ya recibida");
    let reception = answering(answer).send(b"<factura/>").unwrap();
    assert!(!reception.received && reception.already_there() && !reception.number_taken());
    let said = Message {
        identifier: "43".into(),
        text: "CLAVE ACCESO REGISTRADA".into(),
        detail: "ya recibida".into(),
        kind: "ERROR".into(),
    };
    assert_eq!(reception.messages, [said]);
}

#[test]
fn a_number_registered_under_another_access_key_is_taken_and_not_there() {
    let answer = returned("45", "SECUENCIAL REGISTRADO", "");
    let reception = answering(answer).send(b"<factura/>").unwrap();
    assert!(!reception.received && reception.number_taken() && !reception.already_there());
}

#[test]
fn a_voucher_turned_down_keeps_the_record_and_the_reasons() {
    let messages = message("39", "FIRMA INVALIDA", "cadena de confianza");
    let record = a_record("NO AUTORIZADO", "<factura/>", &messages);
    let server = Server::always(200, authorization("Comprobante", &record));
    let answer = services(&server).authorize(KEY).unwrap().unwrap();
    let asked = &server.asked()[0];
    assert_eq!(asked.target, "/comprobantes-electronicos-ws/AutorizacionComprobantesOffline");
    assert!(asked.body.contains(KEY));
    assert!(!answer.authorized);
    assert_eq!(answer.messages[0].text, "FIRMA INVALIDA");
    assert!(answer.record.contains("<![CDATA[<factura/>]]>"), "{}", answer.record);
    let at = answer.authorized_at.unwrap().timestamp();
    assert_eq!(at.to_string(), "2026-10-27T17:55:15Z");
}

#[test]
fn one_still_processing_is_asked_again_later() {
    assert_eq!(answering(authorization("Comprobante", "")).authorize(KEY).unwrap(), None);
}

#[test]
fn an_sri_that_fails_or_mumbles_is_unavailable() {
    let cut = reception("RECIBIDA", "")[..40].to_owned();
    let stateless = reception("", "");
    for (status, body) in
        [(200, "oops".to_owned()), (503, "<fault/>".to_owned()), (200, cut), (200, stateless)]
    {
        let answer = services(&Server::always(status, body.clone())).send(b"<factura/>");
        assert!(matches!(answer, Err(Error::SriUnavailable(_))), "{status} {body}");
    }
}

#[test]
fn an_sri_that_cannot_be_reached_is_unavailable() {
    let nowhere = SriWebServices::at("http://127.0.0.1:9", Environment::Test, TIMEOUT);
    assert!(matches!(nowhere.authorize(KEY), Err(Error::SriUnavailable(_))));
}

#[test]
fn the_simulated_sri_authorizes_what_it_received_and_nothing_else() {
    let sri = SimulatedSri::default();
    let voucher: AnyVoucher = an_invoice().into();
    let key = voucher.numbered().access_key.clone();
    assert_eq!(sri.authorize(&key).unwrap(), None);
    assert!(sri.send(&signed(voucher.clone())).unwrap().received);
    let answer = sri.authorize(&key).unwrap().unwrap();
    assert!(answer.authorized);
    let tree = Document::parse(&answer.record).unwrap();
    assert_eq!(text_at(tree.root_element(), "numeroAutorizacion"), Some(key.as_str()));
    assert_eq!(text_at(tree.root_element(), "ambiente"), Some("PRUEBAS"));
    assert_eq!(read(&answer.record).unwrap().voucher, voucher);
}

#[test]
fn the_simulated_sri_returns_a_number_sent_again_under_another_access_key() {
    let sri = SimulatedSri::default();
    let (first, mut again) = (an_invoice(), an_invoice());
    again.numbered.access_key = a_key(VoucherKind::Invoice, 7);
    let keys = [&first, &again].map(|voucher| voucher.numbered.access_key.clone());
    assert_ne!(keys[0], keys[1]);
    for _ in 0..2 {
        assert!(sri.send(&signed(first.clone())).unwrap().received);
    }
    let taken = sri.send(&signed(again)).unwrap();
    assert!(taken.number_taken() && !taken.received);
    assert_eq!(sri.authorize(&keys[1]).unwrap(), None);
    assert!(sri.authorize(&keys[0]).unwrap().is_some());
}

fn two_invoices() -> [(String, Vec<u8>); 2] {
    [7, 8].map(|sequential| {
        let mut voucher = an_invoice();
        voucher.numbered.sequential = sequential;
        voucher.numbered.access_key = a_key(VoucherKind::Invoice, sequential);
        (voucher.numbered.access_key.clone(), signed(voucher))
    })
}

#[test]
fn a_lote_carries_its_vouchers_under_a_key_of_its_own() {
    let [(first, one), (second, other)] = two_invoices();
    let kind = VoucherKind::Invoice;
    let key = access_key(ISSUED_ON, kind, RUC, Environment::Test, "001", "900", 1).unwrap();
    let lote = batch(&[one, other], RUC, &key).unwrap();
    let text = String::from_utf8(lote.clone()).unwrap();
    let tree = Document::parse(&text).unwrap();
    let root = tree.root_element();
    assert_eq!((root.tag_name().name(), root.attribute("version")), ("lote", Some("1.0.0")));
    assert_eq!(text_at(root, "claveAcceso"), Some(key.as_str()));
    let sri = SimulatedSri::default();
    assert!(sri.send(&lote).unwrap().received);
    let answers = sri.authorize_batch(&key).unwrap();
    assert_eq!(answers.keys().collect::<Vec<_>>(), [&first, &second]);
    assert!(answers.values().all(|answer| answer.authorized));
}

#[test]
fn a_lote_takes_from_one_to_fifty_vouchers() {
    for count in [0, 51] {
        let refused = batch(&vec![b"<factura/>".to_vec(); count], RUC, KEY);
        assert!(matches!(refused, Err(Error::VoucherInvalid(_))), "{count}");
    }
    assert!(batch(&vec![b"<factura/>".to_vec(); 50], RUC, KEY).is_ok());
}

#[test]
fn a_lotes_authorizations_come_back_by_each_vouchers_key() {
    let [(authorized, one), (refused, other)] = two_invoices();
    let written = |document| String::from_utf8(document).unwrap();
    let records = a_record("AUTORIZADO", &written(one), "<mensajes/>")
        + &a_record("NO AUTORIZADO", &written(other), "<mensajes/>");
    let server = Server::always(200, authorization("Lote", &records));
    let answers = services(&server).authorize_batch(KEY).unwrap();
    assert!(answers[&authorized].authorized && !answers[&refused].authorized);
    assert!(server.asked()[0].body.contains("autorizacionComprobanteLote"));
}
