//! Small dependency-free YAML subset reader used by optional integrations.
//! It covers the Spring-style configuration shape used by Atlas (`maps`,
//! lists, booleans, numbers, quoted strings and `${ENV:default}` values)
//! without forcing every consumer to install a YAML runtime.
use crate::{AtlasError, AtlasResult};
use serde_json::{Map, Value};
use std::{env, fs, path::Path};

pub fn load_yaml_file(path: impl AsRef<Path>) -> AtlasResult<Value> {
    let text = fs::read_to_string(path)
        .map_err(|e| AtlasError::new(format!("cannot read configuration: {e}")))?;
    parse_yaml(&text)
}

pub fn parse_yaml(text: &str) -> AtlasResult<Value> {
    let lines: Vec<(usize, String)> = text
        .lines()
        .filter_map(|line| {
            let line = strip_comment(line).trim_end();
            if line.trim().is_empty() {
                None
            } else {
                Some((
                    line.len() - line.trim_start().len(),
                    line.trim().to_string(),
                ))
            }
        })
        .collect();
    if lines.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let (value, next) = parse_block(&lines, 0, lines[0].0)?;
    if next != lines.len() {
        return Err(AtlasError::new("invalid YAML configuration"));
    }
    Ok(expand_env(value))
}

fn parse_block(
    lines: &[(usize, String)],
    mut index: usize,
    indent: usize,
) -> AtlasResult<(Value, usize)> {
    let list = lines[index].1.starts_with('-');
    if list {
        let mut values = Vec::new();
        while index < lines.len() && lines[index].0 == indent && lines[index].1.starts_with('-') {
            let raw = lines[index].1[1..].trim();
            index += 1;
            if raw.is_empty() {
                if index < lines.len() && lines[index].0 > indent {
                    let (value, next) = parse_block(lines, index, lines[index].0)?;
                    values.push(value);
                    index = next;
                } else {
                    values.push(Value::Null);
                }
            } else if let Some((key, value)) = split_key(raw) {
                let mut map = Map::new();
                if value.trim().is_empty() && index < lines.len() && lines[index].0 > indent {
                    let (nested, next) = parse_block(lines, index, lines[index].0)?;
                    map.insert(key.into(), nested);
                    index = next;
                } else {
                    map.insert(key.into(), scalar(value));
                }
                while index < lines.len() && lines[index].0 > indent {
                    let child_indent = lines[index].0;
                    if lines[index].1.starts_with('-') {
                        break;
                    }
                    let (child, next) = parse_block(lines, index, child_indent)?;
                    if let Value::Object(child_map) = child {
                        map.extend(child_map);
                    }
                    index = next;
                }
                values.push(Value::Object(map));
            } else {
                values.push(scalar(raw));
            }
        }
        Ok((Value::Array(values), index))
    } else {
        let mut map = Map::new();
        while index < lines.len() && lines[index].0 == indent && !lines[index].1.starts_with('-') {
            let (key, value) = split_key(&lines[index].1)
                .ok_or_else(|| AtlasError::new("invalid YAML map entry"))?;
            index += 1;
            if value.trim().is_empty() {
                if index < lines.len() && lines[index].0 > indent {
                    let (nested, next) = parse_block(lines, index, lines[index].0)?;
                    map.insert(key.into(), nested);
                    index = next;
                } else {
                    map.insert(key.into(), Value::Null);
                }
            } else {
                map.insert(key.into(), scalar(value));
            }
        }
        Ok((Value::Object(map), index))
    }
}

fn split_key(line: &str) -> Option<(&str, &str)> {
    line.split_once(':')
        .map(|(key, value)| (key.trim().trim_matches(['"', '\'']), value.trim()))
}
fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    for (index, ch) in line.char_indices() {
        match (quote, ch) {
            (None, '\'' | '"') => quote = Some(ch),
            (Some(q), c) if q == c => quote = None,
            (None, '#') => return &line[..index],
            _ => {}
        }
    }
    line
}

fn scalar(raw: &str) -> Value {
    let raw = raw.trim();
    if raw.starts_with('[') && raw.ends_with(']') {
        return Value::Array(
            raw[1..raw.len() - 1]
                .split(',')
                .filter(|v| !v.trim().is_empty())
                .map(scalar)
                .collect(),
        );
    }
    if raw.starts_with('{') && raw.ends_with('}') {
        return Value::String(raw.to_string());
    }
    if (raw.starts_with('"') && raw.ends_with('"'))
        || (raw.starts_with('\'') && raw.ends_with('\''))
    {
        return Value::String(raw[1..raw.len() - 1].to_string());
    }
    match raw {
        "true" | "True" => Value::Bool(true),
        "false" | "False" => Value::Bool(false),
        "null" | "~" => Value::Null,
        _ => raw
            .parse::<i64>()
            .map(Value::from)
            .or_else(|_| raw.parse::<f64>().map(Value::from))
            .unwrap_or_else(|_| Value::String(raw.into())),
    }
}

pub fn expand_env(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(expand_string(&text)),
        Value::Array(values) => Value::Array(values.into_iter().map(expand_env).collect()),
        Value::Object(values) => Value::Object(
            values
                .into_iter()
                .map(|(k, v)| (k, expand_env(v)))
                .collect(),
        ),
        value => value,
    }
}
fn expand_string(value: &str) -> String {
    let mut output = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("${") {
        output.push_str(&rest[..start]);
        let tail = &rest[start + 2..];
        if let Some(end) = tail.find('}') {
            let expr = &tail[..end];
            let (name, default) = expr.split_once(':').unwrap_or((expr, ""));
            output.push_str(&env::var(name).unwrap_or_else(|_| default.into()));
            rest = &tail[end + 1..];
        } else {
            output.push_str(&rest[start..]);
            return output;
        }
    }
    output.push_str(rest);
    output
}
