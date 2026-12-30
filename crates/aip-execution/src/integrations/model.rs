//! A provider-neutral typed model call, built on a streaming endpoint.
//!
//! A model (`access model.<name>`) is a server-side binding of three things the extension code never sees: the streaming endpoint that
//! carries the credential and the destination (one endpoint per model, so a credential serves exactly one model and the endpoint
//! cannot also be reached as `http.<endpoint>`), the provider's model identifier, and the limits of what may be sent and spent.
//!
//! The extension supplies only a typed request: text messages, a token cap and a temperature. Nothing else reaches the provider
//! (no tools, no provider-specific parameters, no URLs), which is the data scope: an extension can send the text it already holds
//! and nothing the server did not allow. The adapter turns the request into a chat-completions body and the provider's server-sent
//! events into typed `{type: "text", text}` chunks plus one usage summary. Usage is accounted by `model_usage`.

use super::*;

/// How the provider's frames are read. The endpoint is a `StreamFormat::Sse` stream carrying OpenAI-compatible chat completion
/// events (`choices[0].delta.content`, `choices[0].finish_reason`, a final `usage` object).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelProtocol {
    ChatCompletions,
}

impl ModelProtocol {
    pub fn label(self) -> &'static str {
        match self {
            ModelProtocol::ChatCompletions => "chat-completions",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelBudget {
    /// Tokens (input and output) one principal may use of this model per window.
    pub tokens: u64,
    pub window: Duration,
}

#[derive(Clone, Debug)]
pub struct ModelConfig {
    pub name: String,
    /// The streaming endpoint that carries this model's credential. Exclusive to the model.
    pub endpoint: String,
    pub protocol: ModelProtocol,
    /// The provider's model identifier, sent as `model`.
    pub provider_model: String,
    /// All message text of one request together, in bytes.
    pub max_input_bytes: usize,
    pub max_output_tokens: u32,
    pub allow_system_messages: bool,
    pub budget: Option<ModelBudget>,
}

pub const MAX_MODEL_MESSAGES: usize = 64;
pub const MAX_MODEL_INPUT_BYTES: usize = 1024 * 1024;
pub const MAX_MODEL_OUTPUT_TOKENS: u32 = 1_000_000;
/// Accounting window when no budget is configured: usage is still recorded, per day.
pub const DEFAULT_ACCOUNTING_WINDOW: Duration = Duration::from_secs(86_400);
pub const MIN_BUDGET_WINDOW: Duration = Duration::from_secs(60);
pub const MAX_BUDGET_WINDOW: Duration = Duration::from_secs(31 * 86_400);

/// A request that passed the model's data scope: the body to send and what it costs at most.
#[derive(Debug)]
pub struct ModelCall {
    pub body: Value,
    pub input_bytes: u64,
    pub max_tokens: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RequestProblem {
    Shape,
    TooLarge,
    Role,
    Tokens,
}

impl ModelConfig {
    /// Whether the settings are in range (names, limits, budget). The endpoint itself is checked when the model joins a broker.
    pub fn valid_for_service(&self) -> bool {
        self.valid()
    }

    fn valid(&self) -> bool {
        let name_ok =
            |text: &str| !text.is_empty() && text.len() <= 128 && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        name_ok(&self.name)
            && name_ok(&self.endpoint)
            && !self.provider_model.is_empty()
            && self.provider_model.len() <= 256
            && !self.provider_model.chars().any(char::is_control)
            && self.max_input_bytes > 0
            && self.max_input_bytes <= MAX_MODEL_INPUT_BYTES
            && self.max_output_tokens > 0
            && self.max_output_tokens <= MAX_MODEL_OUTPUT_TOKENS
            && self.budget.as_ref().is_none_or(|budget| {
                budget.tokens > 0
                    && i64::try_from(budget.tokens).is_ok()
                    && budget.window >= MIN_BUDGET_WINDOW
                    && budget.window <= MAX_BUDGET_WINDOW
                    // One call must be able to fit the budget, or the model could never be used.
                    && budget.tokens >= u64::from(self.max_output_tokens)
            })
    }

    /// Validates a worker-supplied request against this model's data scope and builds the provider body.
    pub fn build_call(&self, request: &Value) -> Result<ModelCall, RequestProblem> {
        use RequestProblem::*;
        let object = request.as_object().ok_or(Shape)?;
        if object.keys().any(|key| !["messages", "maxTokens", "temperature"].contains(&key.as_str())) {
            return Err(Shape);
        }
        let messages = object.get("messages").and_then(Value::as_array).ok_or(Shape)?;
        if messages.is_empty() || messages.len() > MAX_MODEL_MESSAGES {
            return Err(Shape);
        }
        let mut input_bytes = 0usize;
        let mut body_messages = Vec::with_capacity(messages.len());
        for message in messages {
            let message = message.as_object().filter(|message| message.len() == 2).ok_or(Shape)?;
            let role = message.get("role").and_then(Value::as_str).ok_or(Shape)?;
            let content = message.get("content").and_then(Value::as_str).filter(|content| !content.is_empty()).ok_or(Shape)?;
            match role {
                "user" | "assistant" => {}
                "system" if self.allow_system_messages => {}
                "system" => return Err(Role),
                _ => return Err(Shape),
            }
            input_bytes = input_bytes.saturating_add(content.len());
            body_messages.push(serde_json::json!({"role": role, "content": content}));
        }
        if input_bytes > self.max_input_bytes {
            return Err(TooLarge);
        }
        let max_tokens = match object.get("maxTokens") {
            None => self.max_output_tokens,
            Some(value) => {
                let tokens = value.as_u64().filter(|tokens| (1..=u64::from(self.max_output_tokens)).contains(tokens)).ok_or(Tokens)?;
                u32::try_from(tokens).map_err(|_| Tokens)?
            }
        };
        let mut body = serde_json::json!({
            "model": self.provider_model,
            "messages": body_messages,
            "stream": true,
            "max_tokens": max_tokens,
            "stream_options": {"include_usage": true}
        });
        if let Some(temperature) = object.get("temperature") {
            let temperature = temperature.as_f64().filter(|t| (0.0..=2.0).contains(t)).ok_or(Shape)?;
            body["temperature"] = serde_json::json!(temperature);
        }
        Ok(ModelCall { body, input_bytes: input_bytes as u64, max_tokens })
    }

    /// What one call may be charged at most before the provider reports its usage: every input byte (a token is at least a byte of
    /// text) plus the output cap. The difference to the reported usage is refunded when the call ends cleanly.
    pub fn reserve_tokens(&self, call: &ModelCall) -> u64 {
        call.input_bytes + u64::from(call.max_tokens)
    }
}

/// What one provider frame means for the caller.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FrameMeaning {
    pub text: Option<String>,
    pub finish_reason: Option<String>,
    /// `(input tokens, output tokens)` when the frame carries the provider's usage.
    pub usage: Option<(u64, u64)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FrameProblem {
    /// The provider sent an error object inside the stream, or a frame that is not a chat completion chunk.
    Provider,
}

pub fn read_frame(frame: &Value) -> Result<FrameMeaning, FrameProblem> {
    let object = frame.as_object().ok_or(FrameProblem::Provider)?;
    if object.contains_key("error") {
        return Err(FrameProblem::Provider);
    }
    let mut meaning = FrameMeaning::default();
    if let Some(choice) = object.get("choices").and_then(Value::as_array).and_then(|choices| choices.first()) {
        meaning.text = choice["delta"]["content"].as_str().filter(|text| !text.is_empty()).map(str::to_owned);
        meaning.finish_reason = choice["finish_reason"].as_str().map(str::to_owned);
    }
    if let Some(usage) = object.get("usage").filter(|usage| usage.is_object()) {
        let input = usage["prompt_tokens"].as_u64().ok_or(FrameProblem::Provider)?;
        let output = usage["completion_tokens"].as_u64().ok_or(FrameProblem::Provider)?;
        meaning.usage = Some((input, output));
    }
    Ok(meaning)
}

impl Broker {
    /// Binds models to streaming endpoints. A model's endpoint must be a configured SSE stream endpoint used by no other model.
    /// The model configuration joins the fingerprint like any integration change.
    pub fn with_models(mut self, models: Vec<ModelConfig>) -> Result<Self, Error> {
        let mut entries = Vec::new();
        for model in models {
            let endpoint_is_sse = self.streams.get(&model.endpoint).is_some_and(|stream| stream.format() == StreamFormat::Sse);
            if !model.valid()
                || !endpoint_is_sse
                || self.models.contains_key(&model.name)
                || self.models.values().any(|other| other.endpoint == model.endpoint)
            {
                return Err(Error::InvalidConfiguration);
            }
            entries.push(serde_json::json!([
                model.name,
                model.endpoint,
                model.protocol.label(),
                model.provider_model,
                model.max_input_bytes,
                model.max_output_tokens,
                model.allow_system_messages,
                model.budget.as_ref().map(|budget| (budget.tokens, budget.window.as_secs()))
            ]));
            self.models.insert(model.name.clone(), model);
        }
        if !entries.is_empty() {
            entries.sort_by_key(|entry| entry[0].as_str().unwrap_or_default().to_string());
            let canonical = serde_json::to_vec(&(&self.fingerprint, "aip-model-v1", entries)).map_err(|_| Error::InvalidConfiguration)?;
            self.fingerprint = Sha256::digest(canonical).iter().map(|byte| format!("{byte:02x}")).collect();
        }
        Ok(self)
    }

    pub fn model(&self, name: &str) -> Option<&ModelConfig> {
        self.models.get(name)
    }

    /// Whether the streaming endpoint belongs to a model. Such an endpoint is reachable only through `access model.<name>`.
    pub fn is_model_endpoint(&self, endpoint: &str) -> bool {
        self.models.values().any(|model| model.endpoint == endpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config() -> ModelConfig {
        ModelConfig {
            name: "assistant".into(),
            endpoint: "llm".into(),
            protocol: ModelProtocol::ChatCompletions,
            provider_model: "local-1".into(),
            max_input_bytes: 100,
            max_output_tokens: 50,
            allow_system_messages: false,
            budget: None,
        }
    }

    #[test]
    fn only_the_typed_request_reaches_the_provider() {
        let call = config().build_call(&json!({"messages":[{"role":"user","content":"hi"}],"maxTokens":10,"temperature":0.5})).unwrap();
        assert_eq!(call.body["model"], "local-1");
        assert_eq!(call.body["max_tokens"], 10);
        assert_eq!(call.body["stream"], true);
        assert_eq!(call.body["messages"], json!([{"role":"user","content":"hi"}]));
        assert_eq!((call.input_bytes, config().reserve_tokens(&call)), (2, 12));
        let mut with_system = config();
        with_system.allow_system_messages = true;
        assert!(with_system.build_call(&json!({"messages":[{"role":"system","content":"be brief"},{"role":"user","content":"hi"}]})).is_ok());
    }

    #[test]
    fn requests_outside_the_data_scope_are_refused() {
        let user = |content: &str| json!({"role":"user","content":content});
        let cases: Vec<(&str, Value, RequestProblem)> = vec![
            ("not an object", json!("hi"), RequestProblem::Shape),
            ("provider parameter", json!({"messages":[user("hi")],"tools":[]}), RequestProblem::Shape),
            ("model override", json!({"messages":[user("hi")],"model":"expensive"}), RequestProblem::Shape),
            ("no messages", json!({"messages":[]}), RequestProblem::Shape),
            ("message extra key", json!({"messages":[{"role":"user","content":"hi","name":"x"}]}), RequestProblem::Shape),
            ("empty content", json!({"messages":[user("")]}), RequestProblem::Shape),
            ("non-text content", json!({"messages":[{"role":"user","content":[{"type":"image"}]}]}), RequestProblem::Shape),
            ("unknown role", json!({"messages":[{"role":"tool","content":"x"}]}), RequestProblem::Shape),
            ("system not allowed", json!({"messages":[{"role":"system","content":"x"}]}), RequestProblem::Role),
            ("input too large", json!({"messages":[user(&"x".repeat(101))]}), RequestProblem::TooLarge),
            ("tokens over cap", json!({"messages":[user("hi")],"maxTokens":51}), RequestProblem::Tokens),
            ("tokens zero", json!({"messages":[user("hi")],"maxTokens":0}), RequestProblem::Tokens),
            ("tokens fractional", json!({"messages":[user("hi")],"maxTokens":1.5}), RequestProblem::Tokens),
            ("temperature high", json!({"messages":[user("hi")],"temperature":3}), RequestProblem::Shape),
        ];
        for (case, request, expected) in cases {
            assert_eq!(config().build_call(&request).unwrap_err(), expected, "{case}");
        }
    }

    #[test]
    fn provider_frames_are_read_as_text_finish_and_usage() {
        let text = read_frame(&json!({"choices":[{"delta":{"content":"he"},"finish_reason":null}]})).unwrap();
        assert_eq!(text, FrameMeaning { text: Some("he".into()), finish_reason: None, usage: None });
        let end = read_frame(&json!({"choices":[{"delta":{},"finish_reason":"stop"}]})).unwrap();
        assert_eq!(end.finish_reason.as_deref(), Some("stop"));
        let usage = read_frame(&json!({"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3}})).unwrap();
        assert_eq!(usage.usage, Some((7, 3)));
        assert!(read_frame(&json!({"error":{"message":"overloaded"}})).is_err());
        assert!(read_frame(&json!("text")).is_err());
        assert!(read_frame(&json!({"usage":{"prompt_tokens":"7","completion_tokens":3}})).is_err());
    }

    #[test]
    fn a_model_needs_its_own_sse_endpoint_and_a_budget_that_fits_one_call() {
        let mut budget = config();
        budget.budget = Some(ModelBudget { tokens: 10, window: Duration::from_secs(3600) });
        assert!(!budget.valid(), "a call of up to 50 output tokens cannot fit a budget of 10");
        budget.budget = Some(ModelBudget { tokens: 1000, window: Duration::from_secs(5) });
        assert!(!budget.valid(), "window below the minimum");
        budget.budget = Some(ModelBudget { tokens: 1000, window: Duration::from_secs(3600) });
        assert!(budget.valid());
        let broker = Broker::new(vec![]).unwrap();
        assert!(broker.with_models(vec![config()]).is_err(), "the endpoint does not exist");
    }
}
