use std::error::Error;
use std::sync::{Arc, OnceLock};
use std::thread;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eqinvoice::{SriRegistry, SriWebServices, TIMEOUT, read_credential};
use futures::FutureExt;
use jiff::Timestamp;
use rmcp::handler::server::common::{schema_for_input, schema_for_output};
use rmcp::handler::server::router::tool::{ToolRoute, ToolRouter};
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::model::{
    CallToolResponse, CallToolResult, ContentBlock, Icon, Implementation, JsonObject,
    ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::transport::stdio;
use rmcp::{ErrorData, ServerHandler, ServiceExt, tool_handler};
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::book::Book;
use crate::desk::{Desk, IssuerOptions, Journey, Party};
use crate::errors::{Broken, refused};
use crate::model::StandingField;
use crate::requests::{
    ByDraft, Check, Configure, DraftCreditNote, DraftDebitNote, DraftInvoice,
    DraftPurchaseSettlement, DraftRemissionGuide, DraftWithholding, Forget, ForgetExtraField,
    KeepExtraField, LookUp, Nothing, Period, Register, named, priced, recipients, supports,
};
use crate::settings::read_settings;

const NAME: &str = "eqinvoice";
const TITLE: &str = "EQinvoice";
const ICON: &[u8] = include_bytes!("../icon.svg");
const ICON_TYPE: &str = "image/svg+xml";
const RESULT: &str = "result";
const INSTRUCTIONS: &str = "Electronic vouchers for Ecuador's SRI, issued by the configured \
    issuer: invoices, credit and debit notes, purchase settlements, remission guides and \
    withholdings. Every voucher starts as a draft that comes with a printed preview (a PDF path) \
    to show the user. What one voucher says besides, such as an order number, goes with its draft; \
    what every voucher says is kept once with keep_extra_field. Issue a draft only after the user approves that preview: an authorized \
    voucher cannot be deleted, only offset by a credit note. A pending voucher is asked for again \
    with check_voucher. A number the SRI already has under another access key, because another \
    system issues from the same point, is passed over for the next free one, and the voucher's \
    renumbered line tells the user so.";

/// What a tool does to the book and whether it asks beyond this machine.
#[derive(Clone, Copy)]
struct Hints {
    reads: bool,
    destroys: bool,
    repeats: bool,
    asks: bool,
}

const READS: Hints = Hints { reads: true, destroys: false, repeats: false, asks: false };
const LOOKS_UP: Hints = Hints { asks: true, ..READS };
const DRAFTS: Hints = Hints { reads: false, ..READS };
const KEEPS: Hints = Hints { repeats: true, asks: true, ..DRAFTS };
const NOTES: Hints = Hints { repeats: true, ..DRAFTS };
const REMOVES: Hints = Hints { destroys: true, ..DRAFTS };
const ISSUES: Hints = Hints { asks: true, ..REMOVES };

impl From<Hints> for ToolAnnotations {
    fn from(hints: Hints) -> Self {
        let held = Self::new().read_only(hints.reads).open_world(hints.asks);
        if hints.reads {
            return held;
        }
        held.destructive(hints.destroys).idempotent(hints.repeats)
    }
}

/// What a tool answers: a record, or a list whose items go one by one.
trait Answer: Serialize {
    fn schema() -> Arc<JsonObject>;
    fn parts(value: &Value) -> Vec<ContentBlock>;
    fn structured(value: Value) -> Value;
}

fn written(value: &Value) -> ContentBlock {
    ContentBlock::text(value.to_string())
}

/// An answer that is one record.
#[derive(Serialize)]
#[serde(transparent)]
struct One<T>(T);

/// An answer that is a list of records.
#[derive(Serialize)]
#[serde(transparent)]
struct Many<T>(Vec<T>);

#[derive(JsonSchema)]
#[allow(dead_code)]
struct Listed<T> {
    result: Vec<T>,
}

impl<T: Serialize + JsonSchema + 'static> Answer for One<T> {
    fn schema() -> Arc<JsonObject> {
        schema_for_output::<T>()
    }

    fn parts(value: &Value) -> Vec<ContentBlock> {
        vec![written(value)]
    }

    fn structured(value: Value) -> Value {
        value
    }
}

impl<T: Serialize + JsonSchema + 'static> Answer for Many<T> {
    fn schema() -> Arc<JsonObject> {
        schema_for_output::<Listed<T>>()
    }

    fn parts(value: &Value) -> Vec<ContentBlock> {
        match value.as_array() {
            Some(items) if !items.is_empty() => items.iter().map(written).collect(),
            _ => vec![written(value)],
        }
    }

    fn structured(value: Value) -> Value {
        Value::Object(Map::from_iter([(RESULT.to_owned(), value)]))
    }
}

fn answered<T: Answer>(answer: Result<T, Broken>) -> CallToolResult {
    let value = answer.and_then(|answer| Ok(serde_json::to_value(answer)?));
    match value {
        Ok(value) => {
            let mut result = CallToolResult::success(T::parts(&value));
            result.structured_content = Some(T::structured(value));
            result
        }
        Err(broken) => CallToolResult::error(vec![ContentBlock::text(broken.to_string())]),
    }
}

/// The server: the tools it offers and the desk that answers them.
struct Server {
    tools: ToolRouter<Self>,
    desk: Arc<OnceLock<Desk>>,
}

fn open_desk() -> Result<Desk, Broken> {
    let settings = read_settings(|name| std::env::var(name).ok())?;
    let (signature, password) = (settings.signature, settings.password);
    Ok(Desk {
        book: Book::new(settings.book),
        registry: Box::new(SriRegistry::new(TIMEOUT)),
        sri_for: Box::new(|environment| Box::new(SriWebServices::new(environment, TIMEOUT))),
        signature: Box::new(move || read_credential(&signature, &password)),
        clock: Box::new(Timestamp::now),
        wait: Box::new(thread::sleep),
    })
}

fn ready(desk: &OnceLock<Desk>) -> Result<&Desk, Broken> {
    if let Some(desk) = desk.get() {
        return Ok(desk);
    }
    let opened = open_desk()?;
    Ok(desk.get_or_init(|| opened))
}

fn run<A: DeserializeOwned, T: Answer>(
    desk: &OnceLock<Desk>,
    arguments: JsonObject,
    act: fn(&Desk, A) -> Result<T, Broken>,
) -> CallToolResult {
    let asked = serde_path_to_error::deserialize(Value::Object(arguments)).map_err(|broken| {
        refused(match broken.path().to_string().as_str() {
            "." => format!("The arguments do not read: {}", broken.inner()),
            named => format!("{named} does not read: {}", broken.inner()),
        })
    });
    answered(asked.and_then(|asked| act(ready(desk)?, asked)))
}

/// A tool of the desk: its arguments read, its work off the wire and its failures in words.
fn tool<A, T>(
    name: &'static str,
    description: &'static str,
    hints: Hints,
    act: fn(&Desk, A) -> Result<T, Broken>,
) -> ToolRoute<Server>
where
    A: DeserializeOwned + JsonSchema + 'static,
    T: Answer + 'static,
{
    let asked = schema_for_input::<A>().unwrap_or_default();
    let shown = Tool::new(name, description, asked)
        .with_raw_output_schema(T::schema())
        .with_annotations(hints.into());
    ToolRoute::new_dyn(shown, move |context: ToolCallContext<'_, Server>| {
        let desk = context.service.desk.clone();
        let arguments = context.arguments.unwrap_or_default();
        async move {
            tokio::task::spawn_blocking(move || run(&desk, arguments, act))
                .await
                .map(CallToolResponse::from)
                .map_err(|broken| ErrorData::internal_error(broken.to_string(), None))
        }
        .boxed()
    })
}

fn one<T>(answer: Result<T, Broken>) -> Result<One<T>, Broken> {
    answer.map(One)
}

fn many<T>(answer: Result<Vec<T>, Broken>) -> Result<Many<T>, Broken> {
    answer.map(Many)
}

fn tools() -> ToolRouter<Server> {
    let routes = [
        tool(
            "look_up_taxpayer",
            "A RUC as the SRI's registry holds it: legal name, standing, regime and establishments.",
            LOOKS_UP,
            |desk, asked: LookUp| one(desk.look_up(&asked.ruc)),
        ),
        tool(
            "configure_issuer",
            "Who issues: a RUC as the SRI's registry holds it, from that establishment and point.",
            KEEPS,
            |desk, asked: Configure| {
                let options = IssuerOptions {
                    withholding_agent: asked.withholding_agent,
                    special_taxpayer: asked.special_taxpayer,
                    system_provider_ruc: asked.system_provider_ruc,
                };
                one(desk.configure(
                    &asked.ruc,
                    asked.environment,
                    asked.establishment.as_deref(),
                    &asked.point,
                    options,
                ))
            },
        ),
        tool(
            "show_issuer",
            "Who issues now, from which establishment and point, and in which environment.",
            READS,
            |desk, _: Nothing| one(desk.profile()),
        ),
        tool(
            "register_client",
            "A client, supplier, carrier or withheld party kept in the book; a RUC is named by the \
             SRI.",
            KEEPS,
            |desk, asked: Register| {
                one(desk.register_client(Party {
                    identification: asked.identification,
                    email: asked.email,
                    name: asked.name,
                    address: asked.address,
                    foreign: asked.foreign,
                }))
            },
        ),
        tool("list_clients", "Every client in the book.", READS, |desk, _: Nothing| {
            many(desk.clients())
        }),
        tool(
            "forget_client",
            "The client taken out of the book; the clients left come back.",
            REMOVES,
            |desk, asked: Forget| many(desk.forget_client(&asked.identification)),
        ),
        tool(
            "keep_extra_field",
            "A field for the additional information of every voucher drafted from now on, such as a \
             phone or how to pay; every field kept comes back.",
            NOTES,
            |desk, asked: KeepExtraField| {
                let KeepExtraField { name, value, kinds } = asked;
                many(desk.keep_extra_field(StandingField { name, value, kinds }))
            },
        ),
        tool(
            "list_extra_fields",
            "Every field the book adds to new drafts, with the vouchers that carry it.",
            READS,
            |desk, _: Nothing| many(desk.extra_fields()),
        ),
        tool(
            "forget_extra_field",
            "The field taken out of the book; drafts already made keep it, and the fields left come \
             back.",
            REMOVES,
            |desk, asked: ForgetExtraField| many(desk.forget_extra_field(&asked.name)),
        ),
        tool(
            "draft_invoice",
            "An invoice drafted for a client, with the voucher it would become and its printed \
             preview.",
            DRAFTS,
            |desk, asked: DraftInvoice| {
                let lines = priced(asked.lines)?;
                one(desk.draft_invoice(
                    &asked.client,
                    lines,
                    asked.payment_form,
                    named(asked.extra),
                ))
            },
        ),
        tool(
            "draft_credit_note",
            "A credit note drafted against an authorized invoice, with its printed preview.",
            DRAFTS,
            |desk, asked: DraftCreditNote| {
                let lines = priced(asked.lines.unwrap_or_default())?;
                one(desk.draft_credit_note(
                    &asked.invoice_number,
                    &asked.reason,
                    lines,
                    named(asked.extra),
                ))
            },
        ),
        tool(
            "draft_debit_note",
            "A debit note charging more on an authorized invoice, such as interest, with its \
             preview.",
            DRAFTS,
            |desk, asked: DraftDebitNote| {
                let charges = priced(asked.charges)?;
                one(desk.draft_debit_note(
                    &asked.invoice_number,
                    charges,
                    asked.payment_form,
                    named(asked.extra),
                ))
            },
        ),
        tool(
            "draft_purchase_settlement",
            "A purchase settlement for a supplier who issues no vouchers, with its printed preview.",
            DRAFTS,
            |desk, asked: DraftPurchaseSettlement| {
                let lines = priced(asked.lines)?;
                one(desk.draft_purchase_settlement(
                    &asked.supplier,
                    lines,
                    asked.payment_form,
                    named(asked.extra),
                ))
            },
        ),
        tool(
            "draft_remission_guide",
            "A remission guide for goods on the road, to whom and why, with its printed preview.",
            DRAFTS,
            |desk, asked: DraftRemissionGuide| {
                let recipients = recipients(desk, asked.recipients)?;
                let journey = Journey {
                    carrier: asked.carrier,
                    plate: asked.plate,
                    departure: asked.departure,
                    starts_on: asked.starts_on,
                    ends_on: asked.ends_on,
                };
                one(desk.draft_remission_guide(journey, recipients, named(asked.extra)))
            },
        ),
        tool(
            "draft_withholding",
            "A withholding voucher over the purchases it stands on, with its printed preview.",
            DRAFTS,
            |desk, asked: DraftWithholding| {
                one(desk.draft_withholding(
                    &asked.subject,
                    asked.fiscal_period,
                    supports(asked.documents)?,
                    asked.related_party,
                    asked.subject_type,
                    named(asked.extra),
                ))
            },
        ),
        tool(
            "list_drafts",
            "Every draft waiting to be issued, with the voucher it would become now.",
            READS,
            |desk, _: Nothing| many(desk.drafts()),
        ),
        tool(
            "discard_draft",
            "The draft thrown away; the drafts left come back.",
            REMOVES,
            |desk, asked: ByDraft| many(desk.discard(&asked.identifier)),
        ),
        tool(
            "issue_draft",
            "Signs and sends the approved draft; renumbered when the SRI already has its number.",
            ISSUES,
            |desk, asked: ByDraft| one(desk.issue(&asked.identifier)),
        ),
        tool(
            "list_vouchers",
            "Every voucher the issuer numbered in its current environment, as each stands.",
            READS,
            |desk, _: Nothing| many(desk.vouchers()),
        ),
        tool(
            "check_voucher",
            "A pending voucher sent again and asked for at the SRI; any other comes back as it \
             stands.",
            KEEPS,
            |desk, asked: Check| one(desk.check(&asked.number, asked.kind)),
        ),
        tool(
            "summarize_sales",
            "A period's authorized sales per IVA rate, as declared: gross, net of credit notes, \
             IVA.",
            READS,
            |desk, asked: Period| one(desk.sales(asked.since, asked.until)),
        ),
    ];
    let mut router = ToolRouter::new();
    for route in routes {
        router.add_route(route);
    }
    router
}

#[tool_handler(router = self.tools)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        let icon = Icon::new(format!("data:{ICON_TYPE};base64,{}", STANDARD.encode(ICON)))
            .with_mime_type(ICON_TYPE);
        let own = Implementation::new(NAME, env!("CARGO_PKG_VERSION"))
            .with_title(TITLE)
            .with_icons(vec![icon]);
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(own)
            .with_instructions(INSTRUCTIONS)
    }
}

/// Serves the desk over stdio until the client leaves.
pub fn serve() -> Result<(), Box<dyn Error + Send + Sync>> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(async {
        let server = Server { tools: tools(), desk: Arc::default() };
        if let Ok(service) = server.serve(stdio()).await {
            service.waiting().await?;
        }
        Ok(())
    })
}
