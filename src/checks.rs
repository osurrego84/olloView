// Tests sobre la respuesta y extracción de variables (equivalente a los
// scripts de tests de Postman, pero con reglas en vez de JavaScript).

use crate::http::HttpResponse;
use crate::model::*;
use crate::prepare::Vars;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    /// Valor real encontrado (o el motivo del fallo).
    pub detail: String,
}

/// Busca una ruta tipo `data.items[0].id` (también vale `$.data...` o `items.0.id`).
pub fn json_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    let path = path.trim().trim_start_matches('$').trim_start_matches('.');
    let mut cur = value;
    if path.is_empty() {
        return Some(cur);
    }
    for segment in path.split('.') {
        // Un tramo puede ser "items[0][1]" o "[0]".
        let (name, mut rest) = match segment.find('[') {
            Some(i) => (&segment[..i], &segment[i..]),
            None => (segment, ""),
        };
        if !name.is_empty() {
            cur = match cur {
                Value::Object(map) => map.get(name)?,
                Value::Array(items) => items.get(name.parse::<usize>().ok()?)?,
                _ => return None,
            };
        }
        while let Some(inner) = rest.strip_prefix('[') {
            let end = inner.find(']')?;
            let key = inner[..end].trim().trim_matches(|c| c == '"' || c == '\'');
            cur = match cur {
                Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
                Value::Object(map) => map.get(key)?,
                _ => return None,
            };
            rest = &inner[end + 1..];
        }
    }
    Some(cur)
}

/// Texto de un valor JSON: las cadenas sin comillas, el resto como JSON.
fn json_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Valor real que mira una regla. None = no existe.
fn actual(
    target: TestTarget,
    path: &str,
    resp: &HttpResponse,
    json: &Option<Value>,
) -> Option<String> {
    match target {
        TestTarget::Status => Some(resp.status.to_string()),
        TestTarget::Time => Some(resp.elapsed_ms.to_string()),
        TestTarget::Header => resp.header(path.trim()).map(str::to_string),
        TestTarget::Body => Some(resp.body.clone()),
        TestTarget::Json => json
            .as_ref()
            .and_then(|j| json_path(j, path))
            .map(json_text),
    }
}

fn parse_json(resp: &HttpResponse) -> Option<Value> {
    serde_json::from_str(&resp.body).ok()
}

pub fn rule_name(rule: &TestRule) -> String {
    let target = match rule.target {
        TestTarget::Header => format!("Header «{}»", rule.path.trim()),
        TestTarget::Json => format!("JSON «{}»", rule.path.trim()),
        t => t.label().to_string(),
    };
    if rule.op.needs_value() {
        format!("{target} {} {}", rule.op.label(), rule.expected)
    } else {
        format!("{target} {}", rule.op.label())
    }
}

fn numbers(a: &str, b: &str) -> Option<(f64, f64)> {
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

pub fn run_tests(rules: &[TestRule], resp: &HttpResponse, vars: &Vars) -> Vec<TestResult> {
    let json = if rules
        .iter()
        .any(|r| r.enabled && r.target == TestTarget::Json)
    {
        parse_json(resp)
    } else {
        None
    };
    rules
        .iter()
        .filter(|r| r.enabled)
        .map(|rule| {
            let mut missing = vec![];
            let expected = vars.apply(&rule.expected, &mut missing);
            let path = vars.apply(&rule.path, &mut missing);
            let value = actual(rule.target, &path, resp, &json);
            let passed = match (rule.op, &value) {
                (TestOp::Exists, v) => v.is_some(),
                (TestOp::NotExists, v) => v.is_none(),
                (_, None) => false,
                (TestOp::Equals, Some(v)) => {
                    v == &expected || numbers(v, &expected).is_some_and(|(a, b)| a == b)
                }
                (TestOp::NotEquals, Some(v)) => {
                    v != &expected && !numbers(v, &expected).is_some_and(|(a, b)| a == b)
                }
                (TestOp::Contains, Some(v)) => v.contains(&expected),
                (TestOp::NotContains, Some(v)) => !v.contains(&expected),
                (TestOp::Greater, Some(v)) => numbers(v, &expected).is_some_and(|(a, b)| a > b),
                (TestOp::Less, Some(v)) => numbers(v, &expected).is_some_and(|(a, b)| a < b),
            };
            let detail = match &value {
                None => "no existe".to_string(),
                Some(_) if rule.target == TestTarget::Body => {
                    format!("body de {} caracteres", resp.body.chars().count())
                }
                Some(v) if v.chars().count() > 80 => {
                    format!("valor: {}…", v.chars().take(80).collect::<String>())
                }
                Some(v) => format!("valor: {v}"),
            };
            let mut name = rule_name(rule);
            if expected != rule.expected {
                name.push_str(&format!(" ({expected})"));
            }
            TestResult {
                name,
                passed,
                detail,
            }
        })
        .collect()
}

/// Valores a guardar en variables: (ámbito, nombre, valor).
pub fn run_extractions(
    list: &[Extraction],
    resp: &HttpResponse,
) -> Vec<(VarScope, String, String)> {
    let json = if list.iter().any(|e| e.source == TestTarget::Json) {
        parse_json(resp)
    } else {
        None
    };
    list.iter()
        .filter(|e| e.enabled && !e.variable.trim().is_empty())
        .filter_map(|e| {
            Some((
                e.scope,
                e.variable.trim().to_string(),
                actual(e.source, &e.path, resp, &json)?,
            ))
        })
        .collect()
}

/// Guarda una variable. Si el ámbito es el entorno y no hay ninguno activo, va a la colección.
/// Devuelve dónde se guardó.
pub fn set_var(
    store: &mut Store,
    col: Option<u64>,
    scope: VarScope,
    name: &str,
    value: &str,
) -> &'static str {
    fn upsert(list: &mut Vec<KeyValue>, name: &str, value: &str) {
        match list.iter_mut().find(|kv| kv.key.trim() == name) {
            Some(kv) => {
                kv.value = value.to_string();
                kv.enabled = true;
            }
            None => list.push(KeyValue::new(name, value)),
        }
    }
    let env = store.active_env;
    match scope {
        VarScope::Environment if env.is_some() => {
            if let Some(e) = store.environments.iter_mut().find(|e| Some(e.id) == env) {
                upsert(&mut e.values, name, value);
            }
            "entorno"
        }
        VarScope::Global => {
            upsert(&mut store.globals, name, value);
            "globales"
        }
        _ => match col.and_then(|c| store.collection_mut(c)) {
            Some(c) => {
                upsert(&mut c.variables, name, value);
                "colección"
            }
            None => {
                upsert(&mut store.globals, name, value);
                "globales"
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(status: u16, body: &str) -> HttpResponse {
        HttpResponse {
            status,
            reason: String::new(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-Id".into(), "7".into()),
            ],
            body: body.into(),
            size: body.len(),
            elapsed_ms: 120,
            truncated: false,
            bytes: None,
        }
    }

    #[test]
    fn json_paths() {
        let v: Value =
            serde_json::from_str(r#"{"data":{"items":[{"id":5,"tags":["a","b"]}]},"ok":true}"#)
                .unwrap();
        assert_eq!(json_path(&v, "data.items[0].id"), Some(&Value::from(5)));
        assert_eq!(
            json_path(&v, "$.data.items[0].tags[1]"),
            Some(&Value::from("b"))
        );
        assert_eq!(json_path(&v, "data.items.0.id"), Some(&Value::from(5)));
        assert_eq!(json_path(&v, "data['items'][0].id"), Some(&Value::from(5)));
        assert_eq!(json_path(&v, "data.nada"), None);
    }

    #[test]
    fn evaluates_rules() {
        let r = resp(200, r#"{"token":"abc","count":3,"user":{"name":"Ana"}}"#);
        let rule = |target, path: &str, op, expected: &str| TestRule {
            enabled: true,
            target,
            path: path.into(),
            op,
            expected: expected.into(),
        };
        let vars = Vars::new(&[&[KeyValue::new("esperado", "Ana")]]);
        let results = run_tests(
            &[
                rule(TestTarget::Status, "", TestOp::Equals, "200"),
                rule(TestTarget::Time, "", TestOp::Less, "500"),
                rule(TestTarget::Header, "content-type", TestOp::Contains, "json"),
                rule(TestTarget::Json, "count", TestOp::Greater, "2"),
                rule(
                    TestTarget::Json,
                    "user.name",
                    TestOp::Equals,
                    "{{esperado}}",
                ),
                rule(TestTarget::Json, "token", TestOp::Exists, ""),
                rule(TestTarget::Json, "error", TestOp::NotExists, ""),
                rule(TestTarget::Body, "", TestOp::Contains, "abc"),
            ],
            &r,
            &vars,
        );
        assert!(results.iter().all(|t| t.passed), "{results:#?}");

        let failed = run_tests(
            &[rule(TestTarget::Status, "", TestOp::Equals, "201")],
            &r,
            &vars,
        );
        assert!(!failed[0].passed);
        assert_eq!(failed[0].detail, "valor: 200");
    }

    #[test]
    fn extracts_and_saves_variables() {
        let r = resp(200, r#"{"data":{"token":"xyz"}}"#);
        let ex = vec![
            Extraction {
                variable: "token".into(),
                source: TestTarget::Json,
                path: "data.token".into(),
                ..Default::default()
            },
            Extraction {
                variable: "id".into(),
                source: TestTarget::Header,
                path: "x-id".into(),
                scope: VarScope::Global,
                ..Default::default()
            },
            Extraction {
                variable: "falta".into(),
                source: TestTarget::Json,
                path: "nada".into(),
                ..Default::default()
            },
        ];
        let values = run_extractions(&ex, &r);
        assert_eq!(values.len(), 2);

        let mut store = Store::default();
        store.collections.push(Collection::new(1, "c"));
        // Sin entorno activo, lo del entorno va a la colección.
        assert_eq!(
            set_var(&mut store, Some(1), VarScope::Environment, "token", "xyz"),
            "colección"
        );
        store.environments.push(Environment {
            id: 2,
            name: "e".into(),
            values: vec![KeyValue::new("token", "viejo")],
        });
        store.active_env = Some(2);
        assert_eq!(
            set_var(&mut store, Some(1), VarScope::Environment, "token", "nuevo"),
            "entorno"
        );
        assert_eq!(
            store.environments[0].values,
            vec![KeyValue::new("token", "nuevo")]
        );
        set_var(&mut store, Some(1), VarScope::Global, "id", "7");
        assert_eq!(store.globals, vec![KeyValue::new("id", "7")]);
    }
}
