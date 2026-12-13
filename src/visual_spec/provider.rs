//! The seam between an app's model and the core.
//!
//! The core never calls a model, holds a key or writes a prompt. An app
//! implements [`SpecProvider`] around whatever model it uses and hands over
//! the structured output; [`generate`] checks it and, when it is not usable,
//! passes the findings back for another attempt. [`FakeProvider`] answers
//! from a list, so the whole loop runs offline in tests and CI.
//!
//! The same loop drives other checks than [`super::validate`]: the slide
//! deck flow ([`crate::deck`]) sends back measured findings with the page
//! drawn as a PNG, through [`ProviderRequest::context`] and
//! [`ProviderRequest::rendered_png`].

use std::collections::VecDeque;

use serde::Serialize;
use serde_json::Value;

use super::assets::AssetResolver;
use super::model::VisualSpec;
use super::validate::{Diagnostic, has_errors, parse_spec};

/// What the core asks a provider for.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProviderRequest {
    /// The app's own instruction, passed through unchanged.
    pub instruction: String,
    /// 1 for the first attempt.
    pub attempt: u32,
    /// The previous attempt's output, when it was refused.
    pub previous_output: Option<String>,
    /// Why the previous output was refused, each with what to do about it
    /// in `hint`.
    pub diagnostics: Vec<Diagnostic>,
    /// Facts the caller of the loop gives with every attempt, such as the
    /// page, the canvas and the data fields of a deck page. `None` for
    /// [`generate`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
    /// The previous attempt drawn as a PNG, when it could be drawn, for a
    /// provider whose model reads pictures. `None` for [`generate`].
    #[serde(skip)]
    pub rendered_png: Option<Vec<u8>>,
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

/// What a check decided about one output of the provider.
pub(crate) enum Verdict<T> {
    /// Usable; the findings are warnings.
    Accept {
        value: T,
        diagnostics: Vec<Diagnostic>,
    },
    /// Not usable: the findings go back with the next request.
    Refuse {
        diagnostics: Vec<Diagnostic>,
        rendered_png: Option<Vec<u8>>,
    },
}

/// A usable value, the attempt it came from and its warnings.
pub(crate) struct Accepted<T> {
    pub value: T,
    pub attempts: u32,
    pub diagnostics: Vec<Diagnostic>,
}

/// The retry loop every provider-driven flow shares: asks `provider`,
/// checks each output with `check`, and sends a refusal's findings (and
/// the drawing, when the check made one) back with the next request, at
/// most `max_attempts` times.
pub(crate) fn attempt_loop<T>(
    provider: &mut dyn SpecProvider,
    instruction: &str,
    context: Option<Value>,
    max_attempts: u32,
    mut check: impl FnMut(&str, u32) -> Verdict<T>,
) -> Result<Accepted<T>, GenerateFailure> {
    let mut request = ProviderRequest {
        instruction: instruction.to_owned(),
        attempt: 1,
        previous_output: None,
        diagnostics: Vec::new(),
        context: context.clone(),
        rendered_png: None,
    };
    let attempts = max_attempts.max(1);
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
        let (diagnostics, rendered_png) = match check(&output, request.attempt) {
            Verdict::Accept { value, diagnostics } => {
                return Ok(Accepted {
                    value,
                    attempts: request.attempt,
                    diagnostics,
                });
            }
            Verdict::Refuse {
                diagnostics,
                rendered_png,
            } => (diagnostics, rendered_png),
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
            context: context.clone(),
            rendered_png,
        };
    }
}

/// Asks `provider` for a spec until one passes [`super::validate`], at most
/// `options.max_attempts` times, sending back each refusal's findings.
pub fn generate(
    provider: &mut dyn SpecProvider,
    instruction: &str,
    resolver: &dyn AssetResolver,
    options: &GenerateOptions,
) -> Result<Generated, GenerateFailure> {
    let accepted = attempt_loop(
        provider,
        instruction,
        None,
        options.max_attempts,
        |output, _| match parse_spec(output) {
            Ok(spec) => {
                let diagnostics = super::validate(
                    &spec,
                    resolver,
                    &super::ComposeOptions {
                        allow_missing_assets: options.allow_missing_assets,
                        ..super::ComposeOptions::default()
                    },
                );
                if has_errors(&diagnostics) {
                    Verdict::Refuse {
                        diagnostics,
                        rendered_png: None,
                    }
                } else {
                    Verdict::Accept {
                        value: spec,
                        diagnostics,
                    }
                }
            }
            Err(diagnostics) => Verdict::Refuse {
                diagnostics,
                rendered_png: None,
            },
        },
    )?;
    Ok(Generated {
        spec: accepted.value,
        attempts: accepted.attempts,
        diagnostics: accepted.diagnostics,
    })
}
