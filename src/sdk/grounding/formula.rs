//! The arithmetic of a `computed` claim: numbers, input names, `+ - * /`,
//! unary minus and brackets, evaluated in `f64`. Nothing else is read: no
//! functions, no powers, no units.

use std::collections::BTreeMap;

/// Longest formula read, in characters.
pub const MAX_FORMULA_CHARS: usize = 1_000;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Name(String),
    Op(char),
}

fn tokens(formula: &str) -> Result<Vec<Token>, String> {
    if formula.chars().count() > MAX_FORMULA_CHARS {
        return Err(format!(
            "the formula is longer than {MAX_FORMULA_CHARS} characters"
        ));
    }
    let chars: Vec<char> = formula.chars().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        if c.is_whitespace() {
            index += 1;
        } else if c.is_ascii_digit() || c == '.' {
            let start = index;
            while index < chars.len() && (chars[index].is_ascii_digit() || chars[index] == '.') {
                index += 1;
            }
            let text: String = chars[start..index].iter().collect();
            out.push(Token::Number(
                text.parse()
                    .map_err(|_| format!("{text:?} is not a number"))?,
            ));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let start = index;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric() || chars[index] == '_')
            {
                index += 1;
            }
            out.push(Token::Name(chars[start..index].iter().collect()));
        } else if matches!(c, '+' | '-' | '*' | '/' | '(' | ')') {
            out.push(Token::Op(c));
            index += 1;
        } else if matches!(c, '×' | '\u{2212}' | '÷') {
            out.push(Token::Op(match c {
                '×' => '*',
                '÷' => '/',
                _ => '-',
            }));
            index += 1;
        } else {
            return Err(format!(
                "{c:?} is not part of a formula (+ - * / and brackets)"
            ));
        }
    }
    Ok(out)
}

struct Parser<'a> {
    tokens: Vec<Token>,
    position: usize,
    inputs: &'a BTreeMap<String, f64>,
    used: Vec<String>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position)
    }

    fn expression(&mut self, depth: usize) -> Result<f64, String> {
        let mut value = self.term(depth)?;
        while let Some(Token::Op(op @ ('+' | '-'))) = self.peek().cloned() {
            self.position += 1;
            let right = self.term(depth)?;
            value = if op == '+' {
                value + right
            } else {
                value - right
            };
        }
        Ok(value)
    }

    fn term(&mut self, depth: usize) -> Result<f64, String> {
        let mut value = self.factor(depth)?;
        while let Some(Token::Op(op @ ('*' | '/'))) = self.peek().cloned() {
            self.position += 1;
            let right = self.factor(depth)?;
            if op == '/' && right == 0.0 {
                return Err("the formula divides by zero".into());
            }
            value = if op == '*' {
                value * right
            } else {
                value / right
            };
        }
        Ok(value)
    }

    fn factor(&mut self, depth: usize) -> Result<f64, String> {
        if depth > MAX_DEPTH {
            return Err(format!("the formula nests deeper than {MAX_DEPTH}"));
        }
        match self.peek().cloned() {
            Some(Token::Number(value)) => {
                self.position += 1;
                Ok(value)
            }
            Some(Token::Name(name)) => {
                self.position += 1;
                let value = *self
                    .inputs
                    .get(&name)
                    .ok_or_else(|| format!("the formula uses {name}, which is not an input"))?;
                if !self.used.contains(&name) {
                    self.used.push(name);
                }
                Ok(value)
            }
            Some(Token::Op('-')) => {
                self.position += 1;
                Ok(-self.factor(depth + 1)?)
            }
            Some(Token::Op('(')) => {
                self.position += 1;
                let value = self.expression(depth + 1)?;
                if self.peek() != Some(&Token::Op(')')) {
                    return Err("a bracket in the formula is not closed".into());
                }
                self.position += 1;
                Ok(value)
            }
            Some(other) => Err(format!("unexpected {other:?} in the formula")),
            None => Err("the formula ends too early".into()),
        }
    }
}

/// Evaluates `formula` with `inputs` and returns its value and the input
/// names it used.
///
/// # Errors
///
/// When the formula does not parse, names something that is not an input,
/// divides by zero or is not finite.
pub fn evaluate(
    formula: &str,
    inputs: &BTreeMap<String, f64>,
) -> Result<(f64, Vec<String>), String> {
    let mut parser = Parser {
        tokens: tokens(formula)?,
        position: 0,
        inputs,
        used: Vec::new(),
    };
    if parser.tokens.is_empty() {
        return Err("the formula is empty".into());
    }
    let value = parser.expression(0)?;
    if parser.position != parser.tokens.len() {
        return Err(format!(
            "unexpected {:?} in the formula",
            parser.tokens[parser.position]
        ));
    }
    if !value.is_finite() {
        return Err("the formula's value is not finite".into());
    }
    Ok((value, parser.used))
}

/// `value` rounded half away from zero to `decimals` places.
#[must_use]
pub fn round_to(value: f64, decimals: u32) -> f64 {
    let scale = 10f64.powi(decimals.min(15) as i32);
    (value * scale).round() / scale
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(pairs: &[(&str, f64)]) -> BTreeMap<String, f64> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).to_string(), *value))
            .collect()
    }

    #[test]
    fn evaluates_arithmetic_with_precedence() {
        let values = inputs(&[("qty", 40.0), ("price", 1200.0)]);
        assert_eq!(evaluate("qty * price", &values).unwrap().0, 48_000.0);
        assert_eq!(evaluate("qty × price", &values).unwrap().0, 48_000.0);
        assert_eq!(evaluate("1 + 2 * 3", &values).unwrap().0, 7.0);
        assert_eq!(evaluate("(1 + 2) * 3", &values).unwrap().0, 9.0);
        assert_eq!(evaluate("-qty + 50", &values).unwrap().0, 10.0);
        assert_eq!(evaluate("price / qty", &values).unwrap().0, 30.0);
        assert_eq!(
            evaluate("qty * price", &values).unwrap().1,
            ["qty", "price"]
        );
    }

    #[test]
    fn refuses_what_it_does_not_read() {
        let values = inputs(&[("a", 1.0)]);
        assert!(evaluate("a / 0", &values).unwrap_err().contains("zero"));
        assert!(
            evaluate("b + 1", &values)
                .unwrap_err()
                .contains("not an input")
        );
        assert!(evaluate("a ^ 2", &values).is_err());
        assert!(
            evaluate("(a + 1", &values)
                .unwrap_err()
                .contains("not closed")
        );
        assert!(evaluate("a a", &values).is_err());
        assert!(evaluate("", &values).is_err());
        assert!(evaluate(&"(".repeat(100), &values).is_err());
        assert!(evaluate(&"1+".repeat(600), &values).is_err());
    }

    #[test]
    fn rounds_half_away_from_zero() {
        assert_eq!(round_to(2.375, 2), 2.38);
        assert_eq!(round_to(-2.5, 0), -3.0);
        assert_eq!(round_to(1234.5678, 0), 1235.0);
    }
}
