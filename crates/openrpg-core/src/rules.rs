//! Bounded, deterministic expression evaluation for formulas and conditions.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::engine::EngineError;

const MAX_SOURCE_BYTES: usize = 4096;
const MAX_TOKENS: usize = 512;
const MAX_NODES: usize = 512;
const MAX_DEPTH: usize = 64;

#[derive(Clone, Debug, PartialEq)]
pub enum RuleValue {
    Number(f64),
    Bool(bool),
    String(String),
    Null,
}

impl RuleValue {
    pub fn from_json(value: &Value) -> Result<Self, EngineError> {
        match value {
            Value::Null => Ok(Self::Null),
            Value::Bool(value) => Ok(Self::Bool(*value)),
            Value::Number(value) => value
                .as_f64()
                .filter(|n| n.is_finite())
                .map(Self::Number)
                .ok_or_else(|| {
                    rule_error("RULE_VALUE_INVALID", "numeric context value must be finite")
                }),
            Value::String(value) => Ok(Self::String(value.clone())),
            _ => Err(rule_error(
                "RULE_VALUE_INVALID",
                "rule context values must be scalar JSON values",
            )),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuleTraceEntry {
    expression: String,
    result: RuleValue,
}

impl RuleTraceEntry {
    pub fn expression(&self) -> &str {
        &self.expression
    }
    pub fn result(&self) -> &RuleValue {
        &self.result
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RuleEvaluation {
    value: RuleValue,
    trace: Vec<RuleTraceEntry>,
}

impl RuleEvaluation {
    pub fn value(&self) -> &RuleValue {
        &self.value
    }
    pub fn trace(&self) -> &[RuleTraceEntry] {
        &self.trace
    }
    pub fn into_value(self) -> RuleValue {
        self.value
    }
}

type RuleFunction =
    std::sync::Arc<dyn Fn(&[RuleValue]) -> Result<RuleValue, EngineError> + Send + Sync>;

#[derive(Clone, Default)]
pub struct FormulaRegistry {
    functions: BTreeMap<String, RuleFunction>,
    frozen: bool,
}

impl FormulaRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn freeze(&mut self) {
        self.frozen = true;
    }

    pub fn register<F>(&mut self, name: impl Into<String>, function: F) -> Result<(), EngineError>
    where
        F: Fn(&[RuleValue]) -> Result<RuleValue, EngineError> + Send + Sync + 'static,
    {
        let name = name.into();
        if self.frozen {
            return Err(rule_error(
                "REGISTRY_FROZEN",
                "formula functions cannot be registered after engine boot",
            ));
        }
        if !valid_identifier(&name) || name.contains('.') {
            return Err(rule_error(
                "RULE_FUNCTION_NAME_INVALID",
                format!("invalid function name {name:?}"),
            ));
        }
        if is_builtin(&name) || self.functions.contains_key(&name) {
            return Err(rule_error(
                "RULE_FUNCTION_DUPLICATE",
                format!("function {name} is already registered or reserved"),
            ));
        }
        self.functions.insert(name, std::sync::Arc::new(function));
        Ok(())
    }

    pub fn evaluate(
        &self,
        source: &str,
        context: &BTreeMap<String, RuleValue>,
    ) -> Result<RuleEvaluation, EngineError> {
        let ast = Parser::new(source)?.parse()?;
        let mut trace = Vec::new();
        let value = self.eval_node(&ast, source, context, &mut trace, 0)?;
        Ok(RuleEvaluation { value, trace })
    }

    pub fn evaluate_formula(
        &self,
        source: &str,
        context: &BTreeMap<String, RuleValue>,
    ) -> Result<(f64, Vec<RuleTraceEntry>), EngineError> {
        let result = self.evaluate(source, context)?;
        match result.value {
            RuleValue::Number(number) => Ok((number, result.trace)),
            _ => Err(rule_error(
                "RULE_FORMULA_NOT_NUMERIC",
                "formula expression must evaluate to a number",
            )),
        }
    }

    pub fn evaluate_condition(
        &self,
        source: &str,
        context: &BTreeMap<String, RuleValue>,
    ) -> Result<(bool, Vec<RuleTraceEntry>), EngineError> {
        let result = self.evaluate(source, context)?;
        match result.value {
            RuleValue::Bool(value) => Ok((value, result.trace)),
            _ => Err(rule_error(
                "RULE_CONDITION_NOT_BOOLEAN",
                "condition expression must evaluate to a boolean",
            )),
        }
    }

    fn eval_node(
        &self,
        node: &Node,
        source: &str,
        context: &BTreeMap<String, RuleValue>,
        trace: &mut Vec<RuleTraceEntry>,
        depth: usize,
    ) -> Result<RuleValue, EngineError> {
        if depth > MAX_DEPTH {
            return Err(rule_error(
                "RULE_DEPTH_EXCEEDED",
                "expression evaluation exceeded the maximum depth",
            ));
        }
        let value = match &node.kind {
            NodeKind::Literal(value) => value.clone(),
            NodeKind::Variable(name) => context.get(name).cloned().ok_or_else(|| {
                rule_error("RULE_VARIABLE_UNKNOWN", format!("unknown variable {name}"))
            })?,
            NodeKind::Unary(operator, operand) => {
                let value = self.eval_node(operand, source, context, trace, depth + 1)?;
                match (operator.as_str(), value) {
                    ("!", RuleValue::Bool(value)) => RuleValue::Bool(!value),
                    ("-", RuleValue::Number(value)) => number(-value)?,
                    ("+", RuleValue::Number(value)) => RuleValue::Number(value),
                    ("!", _) => {
                        return Err(rule_error(
                            "RULE_TYPE_MISMATCH",
                            "logical negation requires a boolean",
                        ));
                    }
                    (_, _) => {
                        return Err(rule_error(
                            "RULE_TYPE_MISMATCH",
                            "numeric unary operator requires a number",
                        ));
                    }
                }
            }
            NodeKind::Binary(operator, left, right) => {
                let lhs = self.eval_node(left, source, context, trace, depth + 1)?;
                if operator == "&&" && lhs == RuleValue::Bool(false) {
                    RuleValue::Bool(false)
                } else if operator == "||" && lhs == RuleValue::Bool(true) {
                    RuleValue::Bool(true)
                } else {
                    let rhs = self.eval_node(right, source, context, trace, depth + 1)?;
                    eval_binary(operator, lhs, rhs)?
                }
            }
            NodeKind::Call(name, args) => {
                let values = args
                    .iter()
                    .map(|arg| self.eval_node(arg, source, context, trace, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                self.call(name, &values)?
            }
        };
        trace.push(RuleTraceEntry {
            expression: source[node.start..node.end].to_owned(),
            result: value.clone(),
        });
        Ok(value)
    }

    fn call(&self, name: &str, args: &[RuleValue]) -> Result<RuleValue, EngineError> {
        if let Some(function) = self.functions.get(name) {
            return function(args);
        }
        let numbers = || {
            args.iter()
                .map(|arg| match arg {
                    RuleValue::Number(value) => Ok(*value),
                    _ => Err(rule_error(
                        "RULE_TYPE_MISMATCH",
                        format!("{name} expects numeric arguments"),
                    )),
                })
                .collect::<Result<Vec<_>, _>>()
        };
        match name {
            "min" | "max" if !args.is_empty() => {
                let values = numbers()?;
                Ok(RuleValue::Number(if name == "min" {
                    values.into_iter().fold(f64::INFINITY, f64::min)
                } else {
                    values.into_iter().fold(f64::NEG_INFINITY, f64::max)
                }))
            }
            "abs" | "floor" | "ceil" | "round" if args.len() == 1 => {
                let value = numbers()?[0];
                number(match name {
                    "abs" => value.abs(),
                    "floor" => value.floor(),
                    "ceil" => value.ceil(),
                    _ => value.round(),
                })
            }
            "clamp" if args.len() == 3 => {
                let values = numbers()?;
                if values[1] > values[2] {
                    return Err(rule_error(
                        "RULE_ARGUMENT_INVALID",
                        "clamp lower bound exceeds upper bound",
                    ));
                }
                number(values[0].clamp(values[1], values[2]))
            }
            "min" | "max" | "abs" | "floor" | "ceil" | "round" | "clamp" => Err(rule_error(
                "RULE_ARGUMENT_INVALID",
                format!("invalid argument count for {name}"),
            )),
            _ => Err(rule_error(
                "RULE_FUNCTION_UNKNOWN",
                format!("unknown function {name}"),
            )),
        }
    }
}

fn eval_binary(operator: &str, lhs: RuleValue, rhs: RuleValue) -> Result<RuleValue, EngineError> {
    use RuleValue::*;
    match (operator, lhs, rhs) {
        ("+", Number(a), Number(b)) => number(a + b),
        ("-", Number(a), Number(b)) => number(a - b),
        ("*", Number(a), Number(b)) => number(a * b),
        ("/", Number(_), Number(0.0)) => {
            Err(rule_error("RULE_DIVISION_BY_ZERO", "division by zero"))
        }
        ("/", Number(a), Number(b)) => number(a / b),
        ("%", Number(_), Number(0.0)) => {
            Err(rule_error("RULE_DIVISION_BY_ZERO", "remainder by zero"))
        }
        ("%", Number(a), Number(b)) => number(a % b),
        ("^", Number(a), Number(b)) => number(a.powf(b)),
        ("&&", Bool(a), Bool(b)) => Ok(Bool(a && b)),
        ("||", Bool(a), Bool(b)) => Ok(Bool(a || b)),
        ("==", a, b) => Ok(Bool(a == b)),
        ("!=", a, b) => Ok(Bool(a != b)),
        ("<", Number(a), Number(b)) => Ok(Bool(a < b)),
        ("<=", Number(a), Number(b)) => Ok(Bool(a <= b)),
        (">", Number(a), Number(b)) => Ok(Bool(a > b)),
        (">=", Number(a), Number(b)) => Ok(Bool(a >= b)),
        ("<", String(a), String(b)) => Ok(Bool(a < b)),
        ("<=", String(a), String(b)) => Ok(Bool(a <= b)),
        (">", String(a), String(b)) => Ok(Bool(a > b)),
        (">=", String(a), String(b)) => Ok(Bool(a >= b)),
        _ => Err(rule_error(
            "RULE_TYPE_MISMATCH",
            format!("operator {operator} received incompatible values"),
        )),
    }
}

fn number(value: f64) -> Result<RuleValue, EngineError> {
    if value.is_finite() {
        Ok(RuleValue::Number(value))
    } else {
        Err(rule_error(
            "RULE_RESULT_NON_FINITE",
            "expression produced a non-finite number",
        ))
    }
}

fn rule_error(code: impl Into<String>, message: impl Into<String>) -> EngineError {
    EngineError::validation(code, message)
}
fn is_builtin(name: &str) -> bool {
    matches!(
        name,
        "min" | "max" | "abs" | "floor" | "ceil" | "round" | "clamp"
    )
}
fn valid_identifier(value: &str) -> bool {
    let mut parts = value.split('.');
    parts.all(|part| {
        let mut chars = part.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }) && !value.is_empty()
}

#[derive(Clone, Debug)]
struct Node {
    kind: NodeKind,
    start: usize,
    end: usize,
}
#[derive(Clone, Debug)]
enum NodeKind {
    Literal(RuleValue),
    Variable(String),
    Unary(String, Box<Node>),
    Binary(String, Box<Node>, Box<Node>),
    Call(String, Vec<Node>),
}

#[derive(Clone, Debug, PartialEq)]
enum TokenKind {
    Number(f64),
    String(String),
    Ident(String),
    Operator(String),
    LeftParen,
    RightParen,
    Comma,
    End,
}
#[derive(Clone, Debug)]
struct Token {
    kind: TokenKind,
    start: usize,
    end: usize,
}

struct Parser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    cursor: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Result<Self, EngineError> {
        if source.len() > MAX_SOURCE_BYTES {
            return Err(rule_error(
                "RULE_SOURCE_TOO_LARGE",
                "expression exceeds 4096 bytes",
            ));
        }
        let tokens = tokenize(source)?;
        Ok(Self {
            source,
            tokens,
            cursor: 0,
            nodes: 0,
        })
    }
    fn parse(mut self) -> Result<Node, EngineError> {
        let node = self.expression(0, 0)?;
        if self.peek().kind != TokenKind::End {
            return Err(self.syntax("unexpected token after expression"));
        }
        Ok(node)
    }
    fn expression(&mut self, min_precedence: u8, depth: usize) -> Result<Node, EngineError> {
        if depth > MAX_DEPTH {
            return Err(rule_error(
                "RULE_DEPTH_EXCEEDED",
                "expression nesting exceeds 64 levels",
            ));
        }
        let mut lhs = self.prefix(depth + 1)?;
        while let TokenKind::Operator(op) = &self.peek().kind {
            let operator = op.clone();
            let Some((precedence, right_assoc)) = precedence(&operator) else {
                break;
            };
            if precedence < min_precedence {
                break;
            }
            self.advance();
            let rhs = self.expression(precedence + u8::from(!right_assoc), depth + 1)?;
            let start = lhs.start;
            let end = rhs.end;
            lhs = self.node(
                NodeKind::Binary(operator, Box::new(lhs), Box::new(rhs)),
                start,
                end,
            )?;
        }
        Ok(lhs)
    }
    fn prefix(&mut self, depth: usize) -> Result<Node, EngineError> {
        if depth > MAX_DEPTH {
            return Err(rule_error(
                "RULE_DEPTH_EXCEEDED",
                "expression nesting exceeds 64 levels",
            ));
        }
        let token = self.advance().clone();
        match token.kind {
            TokenKind::Number(value) => self.node(
                NodeKind::Literal(RuleValue::Number(value)),
                token.start,
                token.end,
            ),
            TokenKind::String(value) => self.node(
                NodeKind::Literal(RuleValue::String(value)),
                token.start,
                token.end,
            ),
            TokenKind::Ident(name) if name == "true" || name == "false" => self.node(
                NodeKind::Literal(RuleValue::Bool(name == "true")),
                token.start,
                token.end,
            ),
            TokenKind::Ident(name) if name == "null" => {
                self.node(NodeKind::Literal(RuleValue::Null), token.start, token.end)
            }
            TokenKind::Ident(name) if self.peek().kind == TokenKind::LeftParen => {
                self.advance();
                let mut args = Vec::new();
                if self.peek().kind != TokenKind::RightParen {
                    loop {
                        args.push(self.expression(0, depth + 1)?);
                        if self.peek().kind != TokenKind::Comma {
                            break;
                        }
                        self.advance();
                    }
                }
                let close = self.advance().clone();
                if close.kind != TokenKind::RightParen {
                    return Err(self.syntax("expected closing parenthesis"));
                }
                self.node(NodeKind::Call(name, args), token.start, close.end)
            }
            TokenKind::Ident(name) => {
                if !valid_identifier(&name) {
                    return Err(self.syntax("invalid variable name"));
                }
                self.node(NodeKind::Variable(name), token.start, token.end)
            }
            TokenKind::Operator(operator) if matches!(operator.as_str(), "!" | "+" | "-") => {
                let operand = self.expression(7, depth + 1)?;
                self.node(
                    NodeKind::Unary(operator, Box::new(operand.clone())),
                    token.start,
                    operand.end,
                )
            }
            TokenKind::LeftParen => {
                let node = self.expression(0, depth + 1)?;
                if self.advance().kind != TokenKind::RightParen {
                    return Err(self.syntax("expected closing parenthesis"));
                }
                Ok(node)
            }
            _ => Err(self
                .syntax("expected a number, variable, function call, or parenthesized expression")),
        }
    }
    fn node(&mut self, kind: NodeKind, start: usize, end: usize) -> Result<Node, EngineError> {
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(rule_error(
                "RULE_COMPLEXITY_EXCEEDED",
                "expression exceeds 512 syntax nodes",
            ));
        }
        Ok(Node { kind, start, end })
    }
    fn peek(&self) -> &Token {
        &self.tokens[self.cursor]
    }
    fn advance(&mut self) -> &Token {
        let index = self.cursor;
        if self.cursor + 1 < self.tokens.len() {
            self.cursor += 1;
        }
        &self.tokens[index]
    }
    fn syntax(&self, message: &str) -> EngineError {
        rule_error(
            "RULE_SYNTAX_ERROR",
            format!(
                "{message} at byte {} in {:?}",
                self.peek().start,
                self.source
            ),
        )
    }
}

fn precedence(operator: &str) -> Option<(u8, bool)> {
    Some(match operator {
        "||" => (1, false),
        "&&" => (2, false),
        "==" | "!=" | "<" | "<=" | ">" | ">=" => (3, false),
        "+" | "-" => (4, false),
        "*" | "/" | "%" => (5, false),
        "^" => (6, true),
        _ => return None,
    })
}

fn tokenize(source: &str) -> Result<Vec<Token>, EngineError> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        let start = index;
        let kind = if bytes[index].is_ascii_digit()
            || (bytes[index] == b'.' && bytes.get(index + 1).is_some_and(u8::is_ascii_digit))
        {
            index += 1;
            while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
                index += 1;
            }
            let value = source[start..index].parse::<f64>().map_err(|_| {
                rule_error(
                    "RULE_NUMBER_INVALID",
                    format!("invalid number at byte {start}"),
                )
            })?;
            if !value.is_finite() {
                return Err(rule_error(
                    "RULE_NUMBER_INVALID",
                    "numeric literals must be finite",
                ));
            }
            TokenKind::Number(value)
        } else if bytes[index] == b'"' || bytes[index] == b'\'' {
            let quote = bytes[index];
            index += 1;
            let mut value = String::new();
            let mut closed = false;
            while index < bytes.len() {
                let byte = bytes[index];
                index += 1;
                if byte == quote {
                    closed = true;
                    break;
                }
                if byte == b'\\' {
                    let escaped = *bytes.get(index).ok_or_else(|| {
                        rule_error("RULE_STRING_INVALID", "unterminated string escape")
                    })?;
                    index += 1;
                    value.push(match escaped {
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'\\' => '\\',
                        b'\'' => '\'',
                        b'"' => '"',
                        _ => {
                            return Err(rule_error(
                                "RULE_STRING_INVALID",
                                "unsupported string escape",
                            ));
                        }
                    });
                } else {
                    let tail = &source[index - 1..];
                    let character = tail.chars().next().ok_or_else(|| {
                        rule_error("RULE_STRING_INVALID", "invalid string character")
                    })?;
                    value.push(character);
                    index = index - 1 + character.len_utf8();
                }
            }
            if !closed {
                return Err(rule_error(
                    "RULE_STRING_INVALID",
                    format!("unterminated string at byte {start}"),
                ));
            }
            TokenKind::String(value)
        } else if bytes[index].is_ascii_alphabetic() || bytes[index] == b'_' {
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'_' | b'.'))
            {
                index += 1;
            }
            TokenKind::Ident(source[start..index].to_owned())
        } else {
            let pair = source
                .get(index..(index + 2).min(bytes.len()))
                .unwrap_or("");
            if matches!(pair, "&&" | "||" | "==" | "!=" | "<=" | ">=") {
                index += 2;
                TokenKind::Operator(pair.to_owned())
            } else {
                index += 1;
                match bytes[start] {
                    b'(' => TokenKind::LeftParen,
                    b')' => TokenKind::RightParen,
                    b',' => TokenKind::Comma,
                    b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'!' | b'<' | b'>' => {
                        TokenKind::Operator((bytes[start] as char).to_string())
                    }
                    _ => {
                        return Err(rule_error(
                            "RULE_CHARACTER_INVALID",
                            format!("unsupported character at byte {start}"),
                        ));
                    }
                }
            }
        };
        tokens.push(Token {
            kind,
            start,
            end: index,
        });
        if tokens.len() > MAX_TOKENS {
            return Err(rule_error(
                "RULE_COMPLEXITY_EXCEEDED",
                "expression exceeds 512 tokens",
            ));
        }
    }
    tokens.push(Token {
        kind: TokenKind::End,
        start: source.len(),
        end: source.len(),
    });
    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context() -> BTreeMap<String, RuleValue> {
        BTreeMap::from([
            ("actor.intelligence".into(), RuleValue::Number(16.0)),
            ("target.fire_resistance".into(), RuleValue::Number(3.0)),
            ("actor.alive".into(), RuleValue::Bool(true)),
        ])
    }

    #[test]
    fn evaluates_arithmetic_precedence_and_traces() {
        let registry = FormulaRegistry::new();
        let (value, trace) = registry
            .evaluate_formula(
                "10 + actor.intelligence * 0.5 - target.fire_resistance",
                &context(),
            )
            .unwrap();
        assert_eq!(value, 15.0);
        assert!(
            trace
                .iter()
                .any(|entry| entry.expression() == "actor.intelligence")
        );
    }

    #[test]
    fn evaluates_boolean_conditions_with_short_circuit() {
        let registry = FormulaRegistry::new();
        let (value, _) = registry
            .evaluate_condition("actor.alive && actor.intelligence >= 12", &context())
            .unwrap();
        assert!(value);
        let (value, trace) = registry
            .evaluate_condition("false && missing.value > 0", &context())
            .unwrap();
        assert!(!value);
        assert!(
            !trace
                .iter()
                .any(|entry| entry.expression() == "missing.value")
        );
    }

    #[test]
    fn builtins_and_custom_functions_are_supported() {
        let mut registry = FormulaRegistry::new();
        registry
            .register("double", |args| match args {
                [RuleValue::Number(value)] => Ok(RuleValue::Number(value * 2.0)),
                _ => Err(rule_error("BAD_ARGS", "double expects one number")),
            })
            .unwrap();
        let (value, _) = registry
            .evaluate_formula("clamp(double(abs(-4)), 0, 7) + max(1, 2)", &BTreeMap::new())
            .unwrap();
        assert_eq!(value, 9.0);
    }

    #[test]
    fn rejects_unsafe_or_unbounded_expressions() {
        let registry = FormulaRegistry::new();
        assert_eq!(
            registry
                .evaluate("std::process::exit()", &BTreeMap::new())
                .unwrap_err()
                .code(),
            "RULE_CHARACTER_INVALID"
        );
        assert_eq!(
            registry
                .evaluate("1 / 0", &BTreeMap::new())
                .unwrap_err()
                .code(),
            "RULE_DIVISION_BY_ZERO"
        );
        assert_eq!(
            registry
                .evaluate(&"1+".repeat(300), &BTreeMap::new())
                .unwrap_err()
                .code(),
            "RULE_COMPLEXITY_EXCEEDED"
        );
    }
}
