use eqinvoice::{Error, IssuerDetails, Registry, SriRegistry, TIMEOUT, Taxpayer};
use serde_json::{Value, json};

use crate::builders::{RUC, a_taxpayer};
use crate::server::{Asked, Server};

const TAXPAYER: &str = "/obtenerPorNumerosRuc";

fn held() -> Value {
    json!([{
        "numeroRuc": RUC,
        "razonSocial": "ACME COMERCIAL S.A.S.",
        "estadoContribuyenteRuc": "ACTIVO",
        "actividadEconomicaPrincipal": "VENTA AL POR MAYOR DE COMPUTADORAS",
        "tipoContribuyente": "SOCIEDAD",
        "regimen": "GENERAL",
        "categoria": null,
        "obligadoLlevarContabilidad": "SI",
        "agenteRetencion": "NO",
        "contribuyenteEspecial": "NO",
    }])
}

fn listed() -> Value {
    json!([{
        "nombreFantasiaComercial": "ACME",
        "tipoEstablecimiento": "MAT",
        "direccionCompleta": "LOJA / LOJA / SUCRE / AV. UNIVERSITARIA 10-20",
        "estado": "ABIERTO",
        "numeroEstablecimiento": "001",
        "matriz": "SI",
    }])
}

fn holding(taxpayers: Value) -> Server {
    Server::answering(move |asked: &Asked| {
        let answer = if asked.target.contains(TAXPAYER) { taxpayers.clone() } else { listed() };
        (200, answer.to_string().into_bytes())
    })
}

fn find(server: &Server) -> eqinvoice::Result<Option<Taxpayer>> {
    SriRegistry::at(&server.host, TIMEOUT).find(RUC)
}

#[test]
fn a_ruc_reads_as_the_taxpayer_with_its_establishments() {
    let server = holding(held());
    let taxpayer = find(&server).unwrap().unwrap();
    assert!(taxpayer.active && taxpayer.keeps_accounts && !taxpayer.withholding_agent);
    assert_eq!(taxpayer.legal_name, "ACME COMERCIAL S.A.S.");
    assert_eq!((taxpayer.regime.as_str(), taxpayer.category.as_str()), ("GENERAL", ""));
    let office = taxpayer.head_office().unwrap();
    assert!(office.number == "001" && office.open);
    assert_eq!(office.trade_name.as_deref(), Some("ACME"));
    let asked = server.asked();
    assert!(asked[0].target.ends_with(&format!("?ruc={RUC}")), "{}", asked[0].target);
    assert!(asked[1].target.ends_with(&format!("?numeroRuc={RUC}")), "{}", asked[1].target);
    let agent = concat!(
        "eqinvoice/",
        env!("CARGO_PKG_VERSION"),
        " (+https://github.com/jahirxtrap/eqinvoice)"
    );
    assert!(asked.iter().all(|asked| asked.header("User-Agent") == Some(agent)));
}

#[test]
fn a_popular_business_reads_its_category() {
    let mut taxpayers = held();
    taxpayers[0]["regimen"] = "RIMPE".into();
    taxpayers[0]["categoria"] = "NEGOCIO POPULAR".into();
    let taxpayer = find(&holding(taxpayers)).unwrap().unwrap();
    assert_eq!(taxpayer.category, "NEGOCIO POPULAR");
    let issuer = taxpayer.issuer(IssuerDetails::default()).unwrap();
    assert!(issuer.rimpe && issuer.popular_business);
}

#[test]
fn a_ruc_nobody_holds_is_none() {
    assert_eq!(find(&Server::always(204, "")).unwrap(), None);
    assert_eq!(find(&Server::always(200, "[]")).unwrap(), None);
}

#[test]
fn a_registry_that_fails_or_mumbles_is_unavailable() {
    for (status, body) in [(503, ""), (404, ""), (200, "<html/>"), (200, "{}")] {
        let answer = find(&Server::always(status, body));
        assert!(matches!(answer, Err(Error::SriUnavailable(_))), "{status} {body}");
    }
}

#[test]
fn a_registry_that_cannot_be_reached_is_unavailable() {
    let nowhere = SriRegistry::at("http://127.0.0.1:9", TIMEOUT);
    assert!(matches!(nowhere.find(RUC), Err(Error::SriUnavailable(_))));
}

#[test]
fn the_taxpayer_issues_from_its_head_office() {
    let issuer = a_taxpayer().issuer(IssuerDetails::default()).unwrap();
    assert_eq!(issuer.head_office_address, "LOJA / LOJA / SUCRE / AV. UNIVERSITARIA 10-20");
    assert!(issuer.keeps_accounts && !issuer.rimpe);
    let entrepreneur =
        Taxpayer { regime: "RIMPE".into(), category: "EMPRENDEDOR".into(), ..a_taxpayer() };
    let issuer = entrepreneur.issuer(IssuerDetails::default()).unwrap();
    assert!(issuer.rimpe && !issuer.popular_business);
    let nowhere = Taxpayer { establishments: vec![], ..a_taxpayer() };
    assert!(nowhere.issuer(IssuerDetails::default()).is_err());
}

#[test]
fn a_withholding_agent_or_special_taxpayer_brings_its_number() {
    let agent = Taxpayer { withholding_agent: true, ..a_taxpayer() };
    let special = Taxpayer { special_taxpayer: true, ..a_taxpayer() };
    let resolution =
        IssuerDetails { withholding_agent: Some("1".into()), ..IssuerDetails::default() };
    let number =
        IssuerDetails { special_taxpayer: Some("5368".into()), ..IssuerDetails::default() };
    for refused in [
        agent.issuer(IssuerDetails::default()),
        special.issuer(IssuerDetails::default()),
        a_taxpayer().issuer(resolution.clone()),
        a_taxpayer().issuer(number.clone()),
    ] {
        assert!(matches!(refused, Err(Error::VoucherInvalid(_))));
    }
    assert_eq!(agent.issuer(resolution).unwrap().withholding_agent.as_deref(), Some("1"));
    assert_eq!(special.issuer(number).unwrap().special_taxpayer.as_deref(), Some("5368"));
}
