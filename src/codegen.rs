// Generador de código: convierte un request preparado en cURL, Python, JavaScript o PowerShell.

use crate::prepare::{Prepared, PreparedBody};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Curl,
    Python,
    JavaScript,
    PowerShell,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::Curl, Lang::Python, Lang::JavaScript, Lang::PowerShell];
    pub fn label(self) -> &'static str {
        match self {
            Lang::Curl => "cURL (bash)",
            Lang::Python => "Python (requests)",
            Lang::JavaScript => "JavaScript (fetch)",
            Lang::PowerShell => "PowerShell",
        }
    }
}

pub fn generate(lang: Lang, p: &Prepared) -> String {
    match lang {
        Lang::Curl => curl(p),
        Lang::Python => python(p),
        Lang::JavaScript => javascript(p),
        Lang::PowerShell => powershell(p),
    }
}

/// Comilla simple para bash: 'it'\''s'
fn sh(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Cadena entre comillas dobles válida en Python y JavaScript.
fn dq(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Comilla simple de PowerShell: 'it''s'
fn ps(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn curl(p: &Prepared) -> String {
    let mut lines = vec![format!(
        "curl --location --request {} {}",
        p.method,
        sh(&p.url)
    )];
    for (k, v) in &p.headers {
        lines.push(format!("--header {}", sh(&format!("{k}: {v}"))));
    }
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Text(t) => lines.push(format!("--data-raw {}", sh(t))),
        PreparedBody::UrlEncoded(pairs) => {
            for (k, v) in pairs {
                lines.push(format!("--data-urlencode {}", sh(&format!("{k}={v}"))));
            }
        }
        PreparedBody::Multipart(parts) => {
            for part in parts {
                let value = if part.is_file {
                    format!("{}=@\"{}\"", part.name, part.value)
                } else {
                    format!("{}={}", part.name, part.value)
                };
                lines.push(format!("--form {}", sh(&value)));
            }
        }
    }
    lines.join(" \\\n  ")
}

fn python(p: &Prepared) -> String {
    let mut out = String::from("import requests\n\n");
    out += &format!("url = {}\n", dq(&p.url));
    let headers: Vec<_> = p
        .headers
        .iter()
        .filter(|(k, _)| {
            !(matches!(p.body, PreparedBody::Multipart(_))
                && k.eq_ignore_ascii_case("content-type"))
        })
        .map(|(k, v)| format!("    {}: {}", dq(k), dq(v)))
        .collect();
    out += &format!("headers = {{\n{}\n}}\n", headers.join(",\n"));
    let mut args = vec!["url".to_string(), "headers=headers".to_string()];
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Text(t) => {
            out += &format!("payload = {}\n", dq(t));
            args.push("data=payload.encode(\"utf-8\")".into());
        }
        PreparedBody::UrlEncoded(pairs) => {
            let items: Vec<_> = pairs
                .iter()
                .map(|(k, v)| format!("    ({}, {})", dq(k), dq(v)))
                .collect();
            out += &format!("payload = [\n{}\n]\n", items.join(",\n"));
            args.push("data=payload".into());
        }
        PreparedBody::Multipart(parts) => {
            let data: Vec<_> = parts
                .iter()
                .filter(|x| !x.is_file)
                .map(|x| format!("    ({}, {})", dq(&x.name), dq(&x.value)))
                .collect();
            let files: Vec<_> = parts
                .iter()
                .filter(|x| x.is_file)
                .map(|x| format!("    ({}, open({}, \"rb\"))", dq(&x.name), dq(&x.value)))
                .collect();
            out += &format!(
                "data = [\n{}\n]\nfiles = [\n{}\n]\n",
                data.join(",\n"),
                files.join(",\n")
            );
            args.push("data=data".into());
            args.push("files=files".into());
        }
    }
    out += &format!(
        "\nresponse = requests.request({}, {})\n\nprint(response.status_code)\nprint(response.text)\n",
        dq(&p.method),
        args.join(", ")
    );
    out
}

fn javascript(p: &Prepared) -> String {
    let mut out = String::new();
    let multipart = matches!(p.body, PreparedBody::Multipart(_));
    let headers: Vec<_> = p
        .headers
        .iter()
        .filter(|(k, _)| !(multipart && k.eq_ignore_ascii_case("content-type")))
        .map(|(k, v)| format!("    {}: {}", dq(k), dq(v)))
        .collect();
    let body = match &p.body {
        PreparedBody::None => None,
        PreparedBody::Text(t) => Some(dq(t)),
        PreparedBody::UrlEncoded(pairs) => {
            out += "const body = new URLSearchParams();\n";
            for (k, v) in pairs {
                out += &format!("body.append({}, {});\n", dq(k), dq(v));
            }
            out += "\n";
            Some("body".into())
        }
        PreparedBody::Multipart(parts) => {
            out += "const body = new FormData();\n";
            for part in parts {
                if part.is_file {
                    out += &format!(
                        "body.append({}, fileInput.files[0], {}); // archivo: {}\n",
                        dq(&part.name),
                        dq(&file_name(&part.value)),
                        part.value
                    );
                } else {
                    out += &format!("body.append({}, {});\n", dq(&part.name), dq(&part.value));
                }
            }
            out += "\n";
            Some("body".into())
        }
    };
    out += &format!(
        "const response = await fetch({}, {{\n  method: {},\n  headers: {{\n{}\n  }}",
        dq(&p.url),
        dq(&p.method),
        headers.join(",\n")
    );
    if let Some(b) = body {
        out += &format!(",\n  body: {b}");
    }
    out += "\n});\n\nconsole.log(response.status);\nconsole.log(await response.text());\n";
    out
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn powershell(p: &Prepared) -> String {
    let mut out = String::new();
    let multipart = matches!(p.body, PreparedBody::Multipart(_));
    let headers: Vec<_> = p
        .headers
        .iter()
        .filter(|(k, _)| !k.eq_ignore_ascii_case("content-type"))
        .map(|(k, v)| format!("    {} = {}", ps(k), ps(v)))
        .collect();
    out += &format!("$headers = @{{\n{}\n}}\n", headers.join("\n"));
    let content_type = p
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.clone());
    let mut args = vec![
        format!("-Uri {}", ps(&p.url)),
        format!("-Method {}", p.method),
        "-Headers $headers".to_string(),
    ];
    match &p.body {
        PreparedBody::None => {}
        PreparedBody::Text(t) => {
            out += &format!("$body = @'\n{t}\n'@\n");
            args.push("-Body $body".into());
        }
        PreparedBody::UrlEncoded(pairs) => {
            let items: Vec<_> = pairs
                .iter()
                .map(|(k, v)| format!("    {} = {}", ps(k), ps(v)))
                .collect();
            out += &format!("$body = @{{\n{}\n}}\n", items.join("\n"));
            args.push("-Body $body".into());
        }
        PreparedBody::Multipart(parts) => {
            let items: Vec<_> = parts
                .iter()
                .map(|x| {
                    if x.is_file {
                        format!("    {} = Get-Item {}", ps(&x.name), ps(&x.value))
                    } else {
                        format!("    {} = {}", ps(&x.name), ps(&x.value))
                    }
                })
                .collect();
            out += "# -Form requiere PowerShell 7 o superior\n";
            out += &format!("$form = @{{\n{}\n}}\n", items.join("\n"));
            args.push("-Form $form".into());
        }
    }
    if let Some(ct) = content_type.filter(|_| !multipart) {
        args.push(format!("-ContentType {}", ps(&ct)));
    }
    out += &format!(
        "\n$response = Invoke-WebRequest {}\n$response.StatusCode\n$response.Content\n",
        args.join(" ")
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prepare::Part;

    fn sample(body: PreparedBody) -> Prepared {
        Prepared {
            method: "POST".into(),
            url: "https://api.x.com/users?q=1".into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Authorization".into(), "Bearer t".into()),
            ],
            body,
            missing: vec![],
        }
    }

    #[test]
    fn curl_snippet_can_be_parsed_back() {
        let p = sample(PreparedBody::Text("{\"nombre\":\"O'Neil\"}".into()));
        let code = generate(Lang::Curl, &p);
        let parsed = crate::curl::parse(&code).unwrap();
        assert_eq!(parsed.method, "POST");
        assert_eq!(parsed.url, p.url);
        assert_eq!(parsed.body, "{\"nombre\":\"O'Neil\"}");
        assert!(
            parsed
                .headers
                .contains(&("Authorization".into(), "Bearer t".into()))
        );
    }

    #[test]
    fn other_languages_mention_everything() {
        let p = sample(PreparedBody::Multipart(vec![
            Part {
                name: "f".into(),
                value: "C:\\a.png".into(),
                is_file: true,
            },
            Part {
                name: "t".into(),
                value: "x".into(),
                is_file: false,
            },
        ]));
        for lang in [Lang::Python, Lang::JavaScript, Lang::PowerShell] {
            let code = generate(lang, &p);
            assert!(code.contains("https://api.x.com/users?q=1"), "{lang:?}");
            assert!(code.contains("Bearer t"), "{lang:?}");
            assert!(code.contains("a.png"), "{lang:?}");
        }
    }
}
