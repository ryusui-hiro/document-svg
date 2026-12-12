//! The seam between an app's model and the core.
//!
//! The core never calls a model, holds a key or writes a prompt. An app
//! implements [`SpecProvider`] around whatever model it uses and hands over
//! the structured output; [`generate`] checks it and, when it is not usable,
//! passes the findings back for another attempt. [`FakeProvider`] answers
//! from a list, so the whole loop runs offline in tests and CI.

use std::collections::VecDeque;

use super::assets::AssetResolver;
use super::model::VisualSpec;
use super::validate::{Diagnostic, has_errors, parse_spec};

/// What the core asks a provider for.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderRequest {
    /// The app's own instruction, passed through unchanged.
    pub instruction: String,
    /// 1 for the first attempt.
    pub attempt: u32,
    /// The previous attempt's output, when it was refused.
    pub previous_output: Option<String>,
    /// Why the previous output was refused.
    pub diagnostics: Vec<Diagnostic>,
}

/// Turns a request into a visual spec as JSON text: the app's model call.
pub trait SpecProvider {
    /// The spec as JSON text, or why none could be produced.
    fn propose(&mut self, request: &ProviderRequest) -> Result<String, String>;
}

/// A provider that answers from a list, one answer per attempt, and records
/// what it was asked.
#[derive(Clone, Debug, Default)]
pub struct FakeProvider {
    answers: VecDeque<Result<String, String>>,
    /// Every request received, in order.
    pub requests: Vec<ProviderRequest>,
}

impl FakeProvider {
    #[must_use]
    pub fn new(answers: impl IntoIterator<Item = String>) -> Self {
        Self {
            answers: answers.into_iter().map(Ok).collect(),
            requests: Vec::new(),
        }
    }

    /// Adds a failure, as a provider that times out or refuses would give.
    #[must_use]
    pub fn then_fail(mut self, message: impl Into<String>) -> Self {
        self.answers.push_back(Err(message.into()));
        self
    }
}

impl SpecProvider for FakeProvider {
    fn propose(&mut self, request: &ProviderRequest) -> Result<String, String> {
        self.requests.push(request.clone());
        self.answers
            .pop_front()
            .unwrap_or_else(|| Err("the fake provider has no more answers".into()))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct GenerateOptions {
    /// Attempts before giving up, at least 1.
    pub max_attempts: u32,
    /// Accept a spec whose pictures cannot be loaded, drawing placeholders.
    pub allow_missing_assets: bool,
}

impl Default for GenerateOptions {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            allow_missing_assets: false,
        }
    }
}

/// A usable spec and how it was reached.
#[derive(Clone, Debug)]
pub struct Generated {
    pub spec: VisualSpec,
    pub attempts: u32,
    /// Warnings about the accepted spec.
    pub diagnostics: Vec<Diagnostic>,
}

/// No attempt produced a usable spec.
#[derive(Clone, Debug)]
pub struct GenerateFailure {
    pub attempts: u32,
    /// The findings about the last output, or the provider's own error as
    /// a `provider` diagnostic.
    pub diagnostics: Vec<Diagnostic>,
    pub last_output: Option<String>,
}

impl std::fmt::Display for GenerateFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "no usable visual spec after {} attempt(s)",
            self.attempts
        )?;
        for diagnostic in &self.diagnostics {
            write!(formatter, "\n- {diagnostic}")?;
        }
        Ok(())
    }
}

impl std::error::Error for GenerateFailure {}

/// Asks `provider` for a spec until one passes [`super::validate`], at most
/// `options.max_attempts` times, sending back each refusal's findings.
pub fn generate(
    provider: &mut dyn SpecProvider,
    instruction: &str,
    resolver: &dyn AssetResolver,
    options: &GenerateOptions,
) -> Result<Generated, GenerateFailure> {
    let mut request = ProviderRequest {
        instruction: instruction.to_owned(),
        attempt: 1,
        previous_output: None,
        diagnostics: Vec::new(),
    };
    let attempts = options.max_attempts.max(1);
    loop {
        let output = match provider.propose(&request) {
            Ok(output) => output,
            Err(message) => {
                return Err(GenerateFailure {
                    attempts: request.attempt,
                    diagnostics: vec![super::validate::diagnostic(
                        super::validate::Severity::Error,
                        "provider",
                        "",
                        None,
                        message,
                        None,
                    )],
                    last_output: request.previous_output,
                });
            }
        };
        let diagnostics = match parse_spec(&output) {
            Ok(spec) => {
                let diagnostics = super::validate(
                    &spec,
                    resolver,
                    &super::ComposeOptions {
                        allow_missing_assets: options.allow_missing_assets,
                        ..super::ComposeOptions::default()
                    },
                );
                if !has_errors(&diagnostics) {
                    return Ok(Generated {
                        spec,
                        attempts: request.attempt,
                        diagnostics,
                    });
                }
                diagnostics
            }
            Err(diagnostics) => diagnostics,
        };
        if request.attempt >= attempts {
            return Err(GenerateFailure {
                attempts: request.attempt,
                diagnostics,
                last_output: Some(output),
            });
        }
        request = ProviderRequest {
            instruction: instruction.to_owned(),
            attempt: request.attempt + 1,
            previous_output: Some(output),
            diagnostics,
        };
    }
}
