//! PDF functions (ISO 32000-1, 7.10): sampled (type 0), exponential
//! (type 2), stitching (type 3) and PostScript calculator (type 4)
//! functions, evaluated for shadings, transfer functions, soft masks and
//! separation and DeviceN tints.
//!
//! Evaluation is bounded: nested functions stop at a fixed depth, and a
//! calculator program that does not parse or runs out of its limits gives
//! no value rather than a guess.

use std::collections::HashMap;
use std::rc::Rc;

use lopdf::{Dictionary, Document, Object, Stream};

use super::{integer, number, numbers};
use crate::pdf::content::decoded_content;

/// What the streams of a function hold, for evaluating it many times: a
/// shading is sampled at hundreds of thousands of points, and unpacking and
/// parsing its program at each took minutes.
///
/// A stream is known by its place in the document, which stays borrowed for
/// as long as the cache lives.
pub(super) struct FunctionCache<'d> {
    document: &'d Document,
    programs: HashMap<*const Stream, Option<Rc<Vec<CalculatorToken>>>>,
    samples: HashMap<*const Stream, Option<Rc<Vec<u8>>>>,
}

impl<'d> FunctionCache<'d> {
    pub(super) fn new(document: &'d Document) -> Self {
        Self {
            document,
            programs: HashMap::new(),
            samples: HashMap::new(),
        }
    }

    pub(super) fn evaluate(&mut self, object: &'d Object, inputs: &[f64]) -> Option<Vec<f64>> {
        evaluate_cached(self, object, inputs, 0)
    }

    fn program(&mut self, stream: &'d Stream) -> Option<Rc<Vec<CalculatorToken>>> {
        const MAX_CALCULATOR_BYTES: usize = 1024 * 1024;
        self.programs
            .entry(std::ptr::from_ref(stream))
            .or_insert_with(|| {
                let source = decoded_content(stream, MAX_CALCULATOR_BYTES).ok()?;
                parse_calculator_function(&source).map(Rc::new)
            })
            .clone()
    }

    fn samples(&mut self, stream: &'d Stream) -> Option<Rc<Vec<u8>>> {
        const MAX_SAMPLED_FUNCTION_BYTES: usize = 64 * 1024 * 1024;
        self.samples
            .entry(std::ptr::from_ref(stream))
            .or_insert_with(|| {
                decoded_content(stream, MAX_SAMPLED_FUNCTION_BYTES)
                    .ok()
                    .map(Rc::new)
            })
            .clone()
    }
}

pub(super) fn evaluate_pdf_function(
    document: &Document,
    object: &Object,
    input: f64,
    depth: usize,
) -> Option<Vec<f64>> {
    evaluate_pdf_function_inputs(document, object, &[input], depth)
}

pub(super) fn evaluate_pdf_function_inputs(
    document: &Document,
    object: &Object,
    inputs: &[f64],
    depth: usize,
) -> Option<Vec<f64>> {
    evaluate_cached(&mut FunctionCache::new(document), object, inputs, depth)
}

fn evaluate_cached<'d>(
    cache: &mut FunctionCache<'d>,
    object: &'d Object,
    inputs: &[f64],
    depth: usize,
) -> Option<Vec<f64>> {
    if depth > 16 {
        return None;
    }
    let document = cache.document;
    let (_, object) = document.dereference(object).ok()?;
    if let Object::Array(functions) = object {
        return functions
            .iter()
            .map(|function| {
                evaluate_cached(cache, function, inputs, depth + 1)
                    .and_then(|values| values.first().copied())
            })
            .collect();
    }
    let dictionary = match object {
        Object::Dictionary(dictionary) => dictionary,
        Object::Stream(stream) => &stream.dict,
        _ => return None,
    };
    let domain = dictionary
        .get(b"Domain")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, usize::MAX))
        .filter(|values| values.len() >= inputs.len() * 2)?;
    let inputs = inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            input.clamp(
                domain[index * 2].min(domain[index * 2 + 1]),
                domain[index * 2].max(domain[index * 2 + 1]),
            )
        })
        .collect::<Vec<_>>();
    let mut output = match dictionary
        .get(b"FunctionType")
        .and_then(Object::as_i64)
        .ok()?
    {
        0 => {
            let Object::Stream(stream) = object else {
                return None;
            };
            evaluate_sampled_function(cache, stream, dictionary, &domain, &inputs)?
        }
        2 => {
            let input = *inputs.first()?;
            let c0 = dictionary
                .get(b"C0")
                .and_then(Object::as_array)
                .ok()
                .map(|values| numbers(values, usize::MAX))
                .unwrap_or_else(|| vec![0.0]);
            let c1 = dictionary
                .get(b"C1")
                .and_then(Object::as_array)
                .ok()
                .map(|values| numbers(values, usize::MAX))
                .unwrap_or_else(|| vec![1.0]);
            let exponent = dictionary
                .get(b"N")
                .ok()
                .and_then(|value| number(Some(value)))
                .unwrap_or(1.0);
            // ISO 32000-1 7.10.3: y = C0 + x^N (C1 - C0) on the clipped
            // input itself. The Domain only clips; it does not rescale, so
            // a Domain of [2 4] runs past C1 and the Range or the colour
            // space clips the result.
            let factor = input.powf(exponent);
            let factor = if factor.is_finite() { factor } else { 0.0 };
            let count = c0.len().max(c1.len());
            (0..count)
                .map(|index| {
                    let first = c0.get(index).copied().unwrap_or(0.0);
                    let second = c1.get(index).copied().unwrap_or(first);
                    first + factor * (second - first)
                })
                .collect()
        }
        3 => {
            let input = *inputs.first()?;
            let functions = dictionary
                .get(b"Functions")
                .and_then(Object::as_array)
                .ok()?;
            if functions.is_empty() {
                return None;
            }
            let bounds = dictionary
                .get(b"Bounds")
                .and_then(Object::as_array)
                .ok()
                .map(|values| numbers(values, usize::MAX))
                .unwrap_or_default();
            let encode = dictionary
                .get(b"Encode")
                .and_then(Object::as_array)
                .ok()
                .map(|values| numbers(values, usize::MAX))
                .unwrap_or_else(|| vec![0.0, 1.0]);
            let segment = bounds
                .iter()
                .position(|bound| input < *bound)
                .unwrap_or(functions.len() - 1)
                .min(functions.len() - 1);
            let lower = if segment == 0 {
                domain[0]
            } else {
                bounds.get(segment - 1).copied().unwrap_or(domain[0])
            };
            let upper = bounds.get(segment).copied().unwrap_or(domain[1]);
            let encoded_start = encode.get(segment * 2).copied().unwrap_or(0.0);
            let encoded_end = encode.get(segment * 2 + 1).copied().unwrap_or(1.0);
            let mapped = if (upper - lower).abs() <= 1e-15 {
                encoded_start
            } else {
                encoded_start + (input - lower) / (upper - lower) * (encoded_end - encoded_start)
            };
            evaluate_cached(cache, &functions[segment], &[mapped], depth + 1)?
        }
        4 => {
            let Object::Stream(stream) = object else {
                return None;
            };
            let program = cache.program(stream)?;
            run_calculator_function(&program, &inputs)?
        }
        _ => return None,
    };
    if let Ok(range) = dictionary.get(b"Range").and_then(Object::as_array) {
        let range = numbers(range, usize::MAX);
        for (index, value) in output.iter_mut().enumerate() {
            if let (Some(minimum), Some(maximum)) = (range.get(index * 2), range.get(index * 2 + 1))
            {
                *value = value.clamp(minimum.min(*maximum), minimum.max(*maximum));
            }
        }
    }
    Some(output)
}

fn evaluate_sampled_function<'d>(
    cache: &mut FunctionCache<'d>,
    stream: &'d Stream,
    dictionary: &Dictionary,
    domain: &[f64],
    inputs: &[f64],
) -> Option<Vec<f64>> {
    if dictionary
        .get(b"Order")
        .ok()
        .and_then(|value| integer(Some(value)))
        .unwrap_or(1)
        != 1
    {
        return None;
    }
    let sizes = dictionary
        .get(b"Size")
        .and_then(Object::as_array)
        .ok()?
        .iter()
        .map(|value| usize::try_from(integer(Some(value))?).ok())
        .collect::<Option<Vec<_>>>()?;
    if sizes.len() != inputs.len() || sizes.is_empty() || sizes.len() > 8 || sizes.contains(&0) {
        return None;
    }
    let bits_per_sample = dictionary
        .get(b"BitsPerSample")
        .ok()
        .and_then(|value| integer(Some(value)))
        .and_then(|value| usize::try_from(value).ok())?;
    if !matches!(bits_per_sample, 1 | 2 | 4 | 8 | 12 | 16 | 24 | 32) {
        return None;
    }
    let range = dictionary
        .get(b"Range")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, usize::MAX))?;
    if range.is_empty() || !range.len().is_multiple_of(2) {
        return None;
    }
    let output_count = range.len() / 2;
    let encode = dictionary
        .get(b"Encode")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, usize::MAX))
        .filter(|values| values.len() >= inputs.len() * 2)
        .unwrap_or_else(|| {
            sizes
                .iter()
                .flat_map(|size| [0.0, size.saturating_sub(1) as f64])
                .collect()
        });
    let decode = dictionary
        .get(b"Decode")
        .and_then(Object::as_array)
        .ok()
        .map(|values| numbers(values, usize::MAX))
        .filter(|values| values.len() >= output_count * 2)
        .unwrap_or_else(|| range.clone());
    let mut encoded = Vec::with_capacity(inputs.len());
    for index in 0..inputs.len() {
        let denominator = domain[index * 2 + 1] - domain[index * 2];
        let value = if denominator.abs() <= 1e-15 {
            encode[index * 2]
        } else {
            encode[index * 2]
                + (inputs[index] - domain[index * 2]) / denominator
                    * (encode[index * 2 + 1] - encode[index * 2])
        };
        encoded.push(value.clamp(0.0, sizes[index].saturating_sub(1) as f64));
    }
    let sample_count = sizes
        .iter()
        .try_fold(1usize, |count, size| count.checked_mul(*size))?;
    let required_bits = sample_count
        .checked_mul(output_count)?
        .checked_mul(bits_per_sample)?;
    let source = cache.samples(stream)?;
    if required_bits > source.len().checked_mul(8)? {
        return None;
    }
    let largest_sample = (1u64 << bits_per_sample) - 1;
    let corner_count = 1usize.checked_shl(u32::try_from(inputs.len()).ok()?)?;
    let mut output = vec![0.0; output_count];
    for corner in 0..corner_count {
        let mut table_index = 0usize;
        let mut stride = 1usize;
        let mut weight = 1.0;
        for dimension in 0..inputs.len() {
            let lower = encoded[dimension].floor() as usize;
            let upper = (lower + 1).min(sizes[dimension] - 1);
            let fraction = encoded[dimension] - lower as f64;
            let use_upper = corner & (1usize << dimension) != 0;
            let coordinate = if use_upper { upper } else { lower };
            weight *= if use_upper { fraction } else { 1.0 - fraction };
            table_index = table_index.checked_add(coordinate.checked_mul(stride)?)?;
            stride = stride.checked_mul(sizes[dimension])?;
        }
        if weight <= 0.0 {
            continue;
        }
        for component in 0..output_count {
            let sample_index = table_index
                .checked_mul(output_count)?
                .checked_add(component)?;
            let raw = read_packed_sample(&source, sample_index, bits_per_sample)?;
            let normalized = raw as f64 / largest_sample as f64;
            let decoded = decode[component * 2]
                + normalized * (decode[component * 2 + 1] - decode[component * 2]);
            output[component] += decoded * weight;
        }
    }
    Some(output)
}

fn read_packed_sample(data: &[u8], sample_index: usize, bits_per_sample: usize) -> Option<u64> {
    let bit_start = sample_index.checked_mul(bits_per_sample)?;
    let bit_end = bit_start.checked_add(bits_per_sample)?;
    if bit_end > data.len().checked_mul(8)? {
        return None;
    }
    let mut value = 0u64;
    for bit_position in bit_start..bit_end {
        let byte = data[bit_position / 8];
        let bit = (byte >> (7 - bit_position % 8)) & 1;
        value = (value << 1) | u64::from(bit);
    }
    Some(value)
}

#[derive(Clone, Debug)]
enum CalculatorToken {
    Number(f64),
    Boolean(bool),
    Procedure(Vec<CalculatorToken>),
    Operator(String),
}

#[derive(Clone, Debug)]
enum CalculatorValue {
    Number(f64),
    Boolean(bool),
    Procedure(Vec<CalculatorToken>),
}

fn parse_calculator_function(source: &[u8]) -> Option<Vec<CalculatorToken>> {
    let source = std::str::from_utf8(source).ok()?;
    let mut position = 0usize;
    let tokens = parse_calculator_tokens(source, &mut position, false)?;
    Some(match <[CalculatorToken; 1]>::try_from(tokens) {
        Ok([CalculatorToken::Procedure(body)]) => body,
        Ok([token]) => vec![token],
        Err(tokens) => tokens,
    })
}

fn run_calculator_function(tokens: &[CalculatorToken], inputs: &[f64]) -> Option<Vec<f64>> {
    let mut stack = inputs
        .iter()
        .copied()
        .map(CalculatorValue::Number)
        .collect::<Vec<_>>();
    let mut operations = 0usize;
    execute_calculator_tokens(tokens, &mut stack, &mut operations, 0)?;
    stack
        .into_iter()
        .map(|value| match value {
            CalculatorValue::Number(value) if value.is_finite() => Some(value),
            _ => None,
        })
        .collect()
}

fn parse_calculator_tokens(
    source: &str,
    position: &mut usize,
    procedure: bool,
) -> Option<Vec<CalculatorToken>> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    while *position < bytes.len() {
        while *position < bytes.len() {
            if bytes[*position] == b'%' {
                while *position < bytes.len() && !matches!(bytes[*position], b'\n' | b'\r') {
                    *position += 1;
                }
            } else if bytes[*position].is_ascii_whitespace() {
                *position += 1;
            } else {
                break;
            }
        }
        if *position >= bytes.len() {
            return (!procedure).then_some(tokens);
        }
        match bytes[*position] {
            b'{' => {
                *position += 1;
                tokens.push(CalculatorToken::Procedure(parse_calculator_tokens(
                    source, position, true,
                )?));
            }
            b'}' => {
                *position += 1;
                return procedure.then_some(tokens);
            }
            _ => {
                let start = *position;
                while *position < bytes.len()
                    && !bytes[*position].is_ascii_whitespace()
                    && !matches!(bytes[*position], b'{' | b'}' | b'%')
                {
                    *position += 1;
                }
                if start == *position {
                    return None;
                }
                let word = &source[start..*position];
                let token = if word == "true" {
                    CalculatorToken::Boolean(true)
                } else if word == "false" {
                    CalculatorToken::Boolean(false)
                } else if let Ok(value) = word.parse::<f64>() {
                    CalculatorToken::Number(value)
                } else {
                    CalculatorToken::Operator(word.to_owned())
                };
                tokens.push(token);
            }
        }
    }
    (!procedure).then_some(tokens)
}

fn execute_calculator_tokens(
    tokens: &[CalculatorToken],
    stack: &mut Vec<CalculatorValue>,
    operations: &mut usize,
    depth: usize,
) -> Option<()> {
    const MAX_OPERATIONS: usize = 100_000;
    const MAX_STACK: usize = 4_096;
    if depth > 64 {
        return None;
    }
    for token in tokens {
        *operations += 1;
        if *operations > MAX_OPERATIONS || stack.len() > MAX_STACK {
            return None;
        }
        match token {
            CalculatorToken::Number(value) => stack.push(CalculatorValue::Number(*value)),
            CalculatorToken::Boolean(value) => stack.push(CalculatorValue::Boolean(*value)),
            CalculatorToken::Procedure(body) => {
                stack.push(CalculatorValue::Procedure(body.clone()));
            }
            CalculatorToken::Operator(operator) => {
                execute_calculator_operator(operator, stack, operations, depth)?;
            }
        }
    }
    Some(())
}

fn calculator_number(stack: &mut Vec<CalculatorValue>) -> Option<f64> {
    match stack.pop()? {
        CalculatorValue::Number(value) => Some(value),
        _ => None,
    }
}

fn calculator_boolean(stack: &mut Vec<CalculatorValue>) -> Option<bool> {
    match stack.pop()? {
        CalculatorValue::Boolean(value) => Some(value),
        _ => None,
    }
}

fn calculator_procedure(stack: &mut Vec<CalculatorValue>) -> Option<Vec<CalculatorToken>> {
    match stack.pop()? {
        CalculatorValue::Procedure(value) => Some(value),
        _ => None,
    }
}

fn calculator_integer(value: f64) -> Option<i64> {
    (value.is_finite() && value >= i64::MIN as f64 && value <= i64::MAX as f64)
        .then_some(value.trunc() as i64)
}

fn execute_calculator_operator(
    operator: &str,
    stack: &mut Vec<CalculatorValue>,
    operations: &mut usize,
    depth: usize,
) -> Option<()> {
    let unary_number = |stack: &mut Vec<CalculatorValue>, function: fn(f64) -> f64| {
        let value = calculator_number(stack)?;
        let result = function(value);
        result
            .is_finite()
            .then(|| stack.push(CalculatorValue::Number(result)))
    };
    let binary_number = |stack: &mut Vec<CalculatorValue>, function: fn(f64, f64) -> f64| {
        let second = calculator_number(stack)?;
        let first = calculator_number(stack)?;
        let result = function(first, second);
        result
            .is_finite()
            .then(|| stack.push(CalculatorValue::Number(result)))
    };
    match operator {
        "abs" => unary_number(stack, f64::abs)?,
        "add" => binary_number(stack, |a, b| a + b)?,
        "atan" => {
            let denominator = calculator_number(stack)?;
            let numerator = calculator_number(stack)?;
            stack.push(CalculatorValue::Number(
                numerator.atan2(denominator).to_degrees().rem_euclid(360.0),
            ));
        }
        "ceiling" => unary_number(stack, f64::ceil)?,
        "cos" => unary_number(stack, |value| value.to_radians().cos())?,
        "cvi" | "truncate" => unary_number(stack, f64::trunc)?,
        "cvr" => unary_number(stack, |value| value)?,
        "div" => binary_number(stack, |a, b| a / b)?,
        "exp" => binary_number(stack, f64::powf)?,
        "floor" => unary_number(stack, f64::floor)?,
        "idiv" => {
            let second = calculator_integer(calculator_number(stack)?)?;
            let first = calculator_integer(calculator_number(stack)?)?;
            stack.push(CalculatorValue::Number((first.checked_div(second)?) as f64));
        }
        "ln" => unary_number(stack, f64::ln)?,
        "log" => unary_number(stack, f64::log10)?,
        "mod" => {
            let second = calculator_integer(calculator_number(stack)?)?;
            let first = calculator_integer(calculator_number(stack)?)?;
            stack.push(CalculatorValue::Number((first.checked_rem(second)?) as f64));
        }
        "mul" => binary_number(stack, |a, b| a * b)?,
        "neg" => unary_number(stack, |value| -value)?,
        "round" => unary_number(stack, f64::round)?,
        "sin" => unary_number(stack, |value| value.to_radians().sin())?,
        "sqrt" => unary_number(stack, f64::sqrt)?,
        "sub" => binary_number(stack, |a, b| a - b)?,
        "eq" | "ne" => {
            let second = stack.pop()?;
            let first = stack.pop()?;
            let equal = match (first, second) {
                (CalculatorValue::Number(a), CalculatorValue::Number(b)) => a == b,
                (CalculatorValue::Boolean(a), CalculatorValue::Boolean(b)) => a == b,
                _ => false,
            };
            stack.push(CalculatorValue::Boolean(if operator == "eq" {
                equal
            } else {
                !equal
            }));
        }
        "ge" | "gt" | "le" | "lt" => {
            let second = calculator_number(stack)?;
            let first = calculator_number(stack)?;
            let value = match operator {
                "ge" => first >= second,
                "gt" => first > second,
                "le" => first <= second,
                _ => first < second,
            };
            stack.push(CalculatorValue::Boolean(value));
        }
        "and" | "or" | "xor" => {
            let second = stack.pop()?;
            let first = stack.pop()?;
            let value = match (first, second) {
                (CalculatorValue::Boolean(a), CalculatorValue::Boolean(b)) => {
                    CalculatorValue::Boolean(match operator {
                        "and" => a && b,
                        "or" => a || b,
                        _ => a ^ b,
                    })
                }
                (CalculatorValue::Number(a), CalculatorValue::Number(b)) => {
                    let a = calculator_integer(a)?;
                    let b = calculator_integer(b)?;
                    CalculatorValue::Number(match operator {
                        "and" => a & b,
                        "or" => a | b,
                        _ => a ^ b,
                    } as f64)
                }
                _ => return None,
            };
            stack.push(value);
        }
        "bitshift" => {
            let shift = calculator_integer(calculator_number(stack)?)?;
            let value = calculator_integer(calculator_number(stack)?)?;
            let result = if shift >= 0 {
                value.checked_shl(u32::try_from(shift).ok()?)?
            } else {
                value.checked_shr(u32::try_from(-shift).ok()?)?
            };
            stack.push(CalculatorValue::Number(result as f64));
        }
        "not" => match stack.pop()? {
            CalculatorValue::Boolean(value) => stack.push(CalculatorValue::Boolean(!value)),
            CalculatorValue::Number(value) => stack.push(CalculatorValue::Number(
                (!calculator_integer(value)?) as f64,
            )),
            _ => return None,
        },
        "copy" => {
            let count = usize::try_from(calculator_integer(calculator_number(stack)?)?).ok()?;
            if count > stack.len() || stack.len() + count > 4_096 {
                return None;
            }
            stack.extend_from_within(stack.len() - count..);
        }
        "dup" => stack.push(stack.last()?.clone()),
        "exch" => {
            let length = stack.len();
            if length < 2 {
                return None;
            }
            stack.swap(length - 1, length - 2);
        }
        "index" => {
            let index = usize::try_from(calculator_integer(calculator_number(stack)?)?).ok()?;
            let value = stack.get(stack.len().checked_sub(index + 1)?)?.clone();
            stack.push(value);
        }
        "pop" => {
            stack.pop()?;
        }
        "roll" => {
            let amount = calculator_integer(calculator_number(stack)?)?;
            let count = usize::try_from(calculator_integer(calculator_number(stack)?)?).ok()?;
            if count > stack.len() || count == 0 {
                return None;
            }
            let start = stack.len() - count;
            stack[start..].rotate_right(amount.rem_euclid(count as i64) as usize);
        }
        "if" => {
            let procedure = calculator_procedure(stack)?;
            if calculator_boolean(stack)? {
                execute_calculator_tokens(&procedure, stack, operations, depth + 1)?;
            }
        }
        "ifelse" => {
            let alternative = calculator_procedure(stack)?;
            let consequent = calculator_procedure(stack)?;
            let procedure = if calculator_boolean(stack)? {
                consequent
            } else {
                alternative
            };
            execute_calculator_tokens(&procedure, stack, operations, depth + 1)?;
        }
        _ => return None,
    }
    Some(())
}

#[cfg(test)]
mod tests {
    fn calculate(source: &[u8], inputs: &[f64]) -> Option<Vec<f64>> {
        super::run_calculator_function(&super::parse_calculator_function(source)?, inputs)
    }

    #[test]
    fn executes_multi_input_pdf_calculator_function() {
        let result = calculate(b"{ pop dup 1 exch sub 0.25 }", &[0.25, 0.75]).unwrap();
        assert_eq!(result, vec![0.25, 0.75, 0.25]);
    }

    #[test]
    fn executes_pdf_calculator_conditionals_and_stack_ops() {
        let result = calculate(
            b"{ dup 0.5 gt { dup 2 mul } { dup 4 mul } ifelse }",
            &[0.75],
        )
        .unwrap();
        assert_eq!(result, vec![0.75, 1.5]);
    }
}
