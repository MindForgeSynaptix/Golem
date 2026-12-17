//! MCP server GOLEMu (docs/13: „vystaví vybrané nástroje GOLEMu jiným agentům“): nástroje
//! z registru projektu přes stdio (`golem mcp serve`), streamable HTTP `/mcp` přijde s démonem.
//!
//! Každé volání projde policy GOLEMu v režimu zvoleném při spuštění. Interaktivní schválení
//! tu není (stdin/stdout jsou protokol), takže `ask` = zamítnuto – projde jen to, co policy
//! povolí bez ptaní. Volání se hlásí přes `on_call` (audit v event store).

use std::sync::Arc;

use golem_tools::{ToolContext, ToolRegistry};
use golem_types::Decision;
use rmcp::ErrorData;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResult, ContentBlock, Implementation, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};

/// Rozhodnutí policy pro (nástroj, argumenty).
pub type Gate = Arc<dyn Fn(&str, &serde_json::Value) -> Decision + Send + Sync>;
/// Hlášení volání: (nástroj, argumenty, rozhodnutí, výsledek `ok` když běželo).
pub type OnCall = Arc<dyn Fn(&str, &serde_json::Value, &Decision, Option<bool>) + Send + Sync>;

#[derive(Clone)]
pub struct GolemMcpServer {
    tools: Arc<ToolRegistry>,
    ctx: Arc<tokio::sync::Mutex<ToolContext>>,
    gate: Gate,
    on_call: Option<OnCall>,
}

impl GolemMcpServer {
    /// `ctx` = kontext projektu (kořen, režim); drží se mezi voláními (např. „přečti než přepíšeš“).
    pub fn new(tools: ToolRegistry, ctx: ToolContext, gate: Gate, on_call: Option<OnCall>) -> Self {
        Self {
            tools: Arc::new(tools),
            ctx: Arc::new(tokio::sync::Mutex::new(ctx)),
            gate,
            on_call,
        }
    }

    fn tool_list(&self) -> Vec<Tool> {
        self.tools
            .names()
            .into_iter()
            .filter_map(|n| self.tools.get(&n))
            .filter_map(|t| {
                let s = t.spec();
                let schema = s.input_schema.as_object()?.clone();
                Some(Tool::new(
                    s.name.clone(),
                    s.description.clone(),
                    Arc::new(schema),
                ))
            })
            .collect()
    }

    /// Jedno volání (bez protokolu – i pro testy).
    pub async fn call(&self, name: &str, args: serde_json::Value) -> (bool, String) {
        let Some(tool) = self.tools.get(name) else {
            return (false, format!("neznámý nástroj {name}"));
        };
        let decision = (self.gate)(name, &golem_tools::policy_view(tool.as_ref(), &args));
        let report = |ok: Option<bool>| {
            if let Some(cb) = &self.on_call {
                cb(name, &args, &decision, ok);
            }
        };
        match &decision {
            Decision::Allow => {}
            Decision::Deny { reason } => {
                report(None);
                return (false, format!("ZAMÍTNUTO policy GOLEMu: {reason}"));
            }
            Decision::Ask { reason, .. } => {
                report(None);
                return (
                    false,
                    format!(
                        "ZAMÍTNUTO: akce vyžaduje schválení ({reason}), které přes MCP server \
                         nejde udělit. Povol ji v policy GOLEMu, nebo spusť server v jiném režimu."
                    ),
                );
            }
        }
        let mut ctx = self.ctx.lock().await;
        let timeout = std::time::Duration::from_secs(tool.spec().timeout_s.max(1));
        let res = tokio::time::timeout(timeout, tool.run(args.clone(), &mut ctx)).await;
        let (ok, text) = match res {
            Ok(Ok(out)) => (out.ok, out.as_text()),
            Ok(Err(e)) => (false, format!("chyba: {e}")),
            Err(_) => (
                false,
                format!("časový limit {} s vypršel", timeout.as_secs()),
            ),
        };
        report(Some(ok));
        (ok, text)
    }
}

impl ServerHandler for GolemMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("golem", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "Nástroje GOLEMu nad jedním projektem. Každé volání hodnotí policy GOLEMu; akce, \
                 které vyžadují schválení, se zamítnou.",
            )
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(self.tool_list()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CallToolResponse, ErrorData> {
        let args = request
            .arguments
            .map(serde_json::Value::Object)
            .unwrap_or_else(|| serde_json::json!({}));
        let (ok, text) = self.call(&request.name, args).await;
        let content = vec![ContentBlock::text(text)];
        Ok(if ok {
            CallToolResult::success(content)
        } else {
            CallToolResult::error(content)
        }
        .into())
    }
}

/// Spustí server na stdin/stdout a běží, dokud klient nezavře spojení.
pub async fn serve_stdio(server: GolemMcpServer) -> Result<(), String> {
    use rmcp::ServiceExt;
    let running = server
        .serve(rmcp::transport::stdio())
        .await
        .map_err(|e| e.to_string())?;
    running.waiting().await.map_err(|e| e.to_string())?;
    Ok(())
}
