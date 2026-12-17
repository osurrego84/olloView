// Parser de comandos cURL (formatos bash, cmd de Windows y PowerShell).

use base64::Engine as _;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct ParsedCurl {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// Opciones que se reconocieron pero no se pueden representar.
    pub ignored: Vec<String>,
}

/// Opciones de curl que llevan un valor y que no usamos (se ignoran junto a su valor).
const FLAGS_WITH_VALUE: &[&str] = &[
    "-o",
    "--output",
    "-m",
    "--max-time",
    "--connect-timeout",
    "-x",
    "--proxy",
    "-w",
    "--write-out",
    "--cacert",
    "--capath",
    "--cert",
    "-E",
    "--key",
    "-T",
    "--upload-file",
    "--retry",
    "--limit-rate",
    "-r",
    "--range",
    "-c",
    "--cookie-jar",
    "-K",
    "--config",
    "--resolve",
    "--interface",
    "-U",
    "--proxy-user",
    "--max-redirs",
    "--cert-type",
    "--key-type",
    "--ciphers",
    "--dns-servers",
    "--retry-delay",
    "--retry-max-time",
    "-y",
    "--speed-time",
    "-Y",
    "--speed-limit",
    "-z",
    "--time-cond",
    "--trace",
    "--trace-ascii",
    "--stderr",
    "--connect-to",
    "--noproxy",
];

/// Opciones sin valor que no afectan al request guardado.
const SILENT_FLAGS: &[&str] = &[
    "-L",
    "--location",
    "-k",
    "--insecure",
    "-s",
    "--silent",
    "-S",
    "--show-error",
    "-v",
    "--verbose",
    "-i",
    "--include",
    "--compressed",
    "-f",
    "--fail",
    "-#",
    "--progress-bar",
    "-N",
    "--no-buffer",
    "--http1.1",
    "--http2",
    "--http2-prior-knowledge",
    "--http3",
    "-g",
    "--globoff",
    "-O",
    "--remote-name",
    "-sS",
    "-sL",
    "-Ls",
    "-sSL",
    "-fsSL",
];

pub fn parse(input: &str) -> Result<ParsedCurl, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Pega un comando cURL.".into());
    }
    let normalized = if looks_like_cmd(input) {
        strip_cmd_carets(input)
    } else {
        input.to_string()
    };
    let tokens = tokenize(&normalized)?;

    let mut idx = 0;
    while tokens.get(idx).is_some_and(|t| t == "$") {
        idx += 1;
    }
    let program = tokens.get(idx).ok_or("Pega un comando cURL.")?;
    let program = program
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(program)
        .to_ascii_lowercase();
    if program != "curl" && program != "curl.exe" {
        return Err("El comando debe empezar por «curl».".into());
    }
    idx += 1;

    let mut method: Option<String> = None;
    let mut url: Option<String> = None;
    let mut headers: Vec<(String, String)> = vec![];
    let mut data: Vec<String> = vec![];
    let mut form: Vec<String> = vec![];
    let mut ignored: Vec<String> = vec![];
    let (mut get, mut head, mut json) = (false, false, false);

    while idx < tokens.len() {
        let tok = tokens[idx].clone();
        idx += 1;

        if !tok.starts_with('-') || tok == "-" {
            if url.is_none() {
                url = Some(tok);
            } else {
                ignored.push(tok);
            }
            continue;
        }

        // Opciones cortas con el valor pegado: -XPOST, -H'Accept: */*'
        let (flag, attached) = if !tok.starts_with("--") {
            match tok.char_indices().nth(2) {
                Some((i, _)) => (tok[..i].to_string(), Some(tok[i..].to_string())),
                None => (tok.clone(), None),
            }
        } else {
            (tok.clone(), None)
        };

        let mut value = |attached: Option<String>| -> Result<String, String> {
            if let Some(v) = attached {
                return Ok(v);
            }
            let v = tokens
                .get(idx)
                .cloned()
                .ok_or_else(|| format!("Falta el valor de {flag}."))?;
            idx += 1;
            Ok(v)
        };

        match flag.as_str() {
            "-X" | "--request" => method = Some(value(attached)?.to_uppercase()),
            "-H" | "--header" => {
                let h = value(attached)?;
                if let Some((k, v)) = h.split_once(':') {
                    headers.push((k.trim().to_string(), v.trim().to_string()));
                } else if let Some(k) = h.strip_suffix(';') {
                    headers.push((k.trim().to_string(), String::new()));
                } else {
                    ignored.push(format!("-H {h}"));
                }
            }
            "-d" | "--data" | "--data-raw" | "--data-binary" | "--data-ascii" => {
                data.push(value(attached)?)
            }
            "--data-urlencode" => data.push(urlencode_field(&value(attached)?)),
            "--json" => {
                data.push(value(attached)?);
                json = true;
            }
            "-F" | "--form" | "--form-string" => form.push(value(attached)?),
            "-G" | "--get" => get = true,
            "-I" | "--head" => head = true,
            "-u" | "--user" => {
                let creds =
                    base64::engine::general_purpose::STANDARD.encode(value(attached)?.as_bytes());
                headers.push(("Authorization".into(), format!("Basic {creds}")));
            }
            "-A" | "--user-agent" => headers.push(("User-Agent".into(), value(attached)?)),
            "-e" | "--referer" => headers.push(("Referer".into(), value(attached)?)),
            "-b" | "--cookie" => headers.push(("Cookie".into(), value(attached)?)),
            "--url" => url = Some(value(attached)?),
            f if FLAGS_WITH_VALUE.contains(&f) => {
                let v = value(attached)?;
                ignored.push(format!("{f} {v}"));
            }
            _ if SILENT_FLAGS.contains(&tok.as_str()) => {}
            _ => ignored.push(tok),
        }
    }

    let mut url = url.ok_or("No se encontró la URL en el comando.")?;
    let has_header = |headers: &[(String, String)], name: &str| {
        headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
    };

    if get && !data.is_empty() {
        let sep = if url.contains('?') { '&' } else { '?' };
        url = format!("{url}{sep}{}", data.join("&"));
        data.clear();
    }

    let body = if !data.is_empty() {
        if json {
            if !has_header(&headers, "Content-Type") {
                headers.push(("Content-Type".into(), "application/json".into()));
            }
            if !has_header(&headers, "Accept") {
                headers.push(("Accept".into(), "application/json".into()));
            }
        } else if !has_header(&headers, "Content-Type") {
            headers.push((
                "Content-Type".into(),
                "application/x-www-form-urlencoded".into(),
            ));
        }
        data.join("&")
    } else if !form.is_empty() {
        ignored.push("-F (multipart): los campos se guardaron como texto en el body".into());
        form.join("\n")
    } else {
        String::new()
    };

    let method = method.unwrap_or_else(|| {
        if head {
            "HEAD".into()
        } else if !body.is_empty() {
            "POST".into()
        } else {
            "GET".into()
        }
    });

    Ok(ParsedCurl {
        method,
        url,
        headers,
        body,
        ignored,
    })
}

/// ¿Es un comando copiado como "cURL (cmd)" de Windows, que usa ^ para escapar?
fn looks_like_cmd(s: &str) -> bool {
    s.contains("^\"") || s.lines().any(|l| l.trim_end().ends_with(" ^"))
}

fn strip_cmd_carets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '^' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\r') => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            Some('\n') => out.push(' '),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Divide el comando en argumentos respetando comillas y escapes al estilo bash.
pub fn tokenize(s: &str) -> Result<Vec<String>, String> {
    let chars: Vec<char> = s.chars().collect();
    let mut tokens = vec![];
    let mut cur = String::new();
    let mut in_token = false;
    let mut i = 0;

    let is_newline_at = |i: usize| -> usize {
        match (chars.get(i), chars.get(i + 1)) {
            (Some('\n'), _) => 1,
            (Some('\r'), Some('\n')) => 2,
            _ => 0,
        }
    };

    while i < chars.len() {
        let c = chars[i];
        match c {
            // Continuación de línea (bash "\" o PowerShell "`") o escape de un carácter.
            '\\' | '`' => {
                let nl = is_newline_at(i + 1);
                if nl > 0 {
                    i += 1 + nl;
                } else if c == '\\' {
                    if let Some(&n) = chars.get(i + 1) {
                        cur.push(n);
                        in_token = true;
                    }
                    i += 2;
                } else {
                    cur.push(c);
                    in_token = true;
                    i += 1;
                }
            }
            '\'' => {
                in_token = true;
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err("Hay una comilla simple sin cerrar.".into()),
                        Some('\'') => {
                            i += 1;
                            break;
                        }
                        Some(&ch) => {
                            cur.push(ch);
                            i += 1;
                        }
                    }
                }
            }
            // Comillas ANSI-C de bash: $'...'
            '$' if chars.get(i + 1) == Some(&'\'') => {
                in_token = true;
                i += 2;
                loop {
                    match chars.get(i) {
                        None => return Err("Hay una comilla simple sin cerrar.".into()),
                        Some('\'') => {
                            i += 1;
                            break;
                        }
                        Some('\\') => {
                            match chars.get(i + 1) {
                                Some('n') => cur.push('\n'),
                                Some('t') => cur.push('\t'),
                                Some('r') => cur.push('\r'),
                                Some(&e @ ('\\' | '\'' | '"')) => cur.push(e),
                                Some(&e) => {
                                    cur.push('\\');
                                    cur.push(e);
                                }
                                None => return Err("Hay una comilla simple sin cerrar.".into()),
                            }
                            i += 2;
                        }
                        Some(&ch) => {
                            cur.push(ch);
                            i += 1;
                        }
                    }
                }
            }
            '"' => {
                in_token = true;
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err("Hay una comilla doble sin cerrar.".into()),
                        Some('"') => {
                            i += 1;
                            break;
                        }
                        Some('\\') => match chars.get(i + 1) {
                            Some(&n @ ('"' | '\\' | '$' | '`')) => {
                                cur.push(n);
                                i += 2;
                            }
                            _ if is_newline_at(i + 1) > 0 => i += 1 + is_newline_at(i + 1),
                            _ => {
                                cur.push('\\');
                                i += 1;
                            }
                        },
                        Some(&ch) => {
                            cur.push(ch);
                            i += 1;
                        }
                    }
                }
            }
            c if c.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut cur));
                    in_token = false;
                }
                i += 1;
            }
            _ => {
                cur.push(c);
                in_token = true;
                i += 1;
            }
        }
    }
    if in_token {
        tokens.push(cur);
    }
    Ok(tokens)
}

/// Codifica un campo como lo hace `curl --data-urlencode`.
fn urlencode_field(field: &str) -> String {
    if field.starts_with('@') {
        return field.to_string();
    }
    match field.split_once('=') {
        Some(("", content)) => percent_encode(content),
        Some((name, content)) => format!("{name}={}", percent_encode(content)),
        None => percent_encode(field),
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(k: &str, v: &str) -> (String, String) {
        (k.into(), v.into())
    }

    #[test]
    fn simple_get() {
        let p = parse("curl https://api.x.com/users").unwrap();
        assert_eq!(p.method, "GET");
        assert_eq!(p.url, "https://api.x.com/users");
        assert!(p.headers.is_empty());
    }

    #[test]
    fn bash_multiline_post_json() {
        let cmd = "curl -X POST 'https://api.x.com/users?x=1' \\\n  -H 'Content-Type: application/json' \\\n  -H \"Authorization: Bearer abc\" \\\n  --data-raw '{\"name\":\"Ana\"}'";
        let p = parse(cmd).unwrap();
        assert_eq!(p.method, "POST");
        assert_eq!(p.url, "https://api.x.com/users?x=1");
        assert_eq!(
            p.headers,
            vec![
                h("Content-Type", "application/json"),
                h("Authorization", "Bearer abc")
            ]
        );
        assert_eq!(p.body, r#"{"name":"Ana"}"#);
    }

    #[test]
    fn data_implies_post_and_form_content_type() {
        let p = parse("curl https://x.com/login -d user=ana -d pass=1").unwrap();
        assert_eq!(p.method, "POST");
        assert_eq!(p.body, "user=ana&pass=1");
        assert_eq!(
            p.headers,
            vec![h("Content-Type", "application/x-www-form-urlencoded")]
        );
    }

    #[test]
    fn attached_values_and_silent_flags() {
        let p = parse("curl -sSL -XPUT -H'Accept: */*' --compressed https://x.com/a").unwrap();
        assert_eq!(p.method, "PUT");
        assert_eq!(p.headers, vec![h("Accept", "*/*")]);
        assert!(p.ignored.is_empty(), "{:?}", p.ignored);
    }

    #[test]
    fn windows_cmd_format() {
        let cmd = "curl ^\"https://x.com/api^\" ^\r\n  -H ^\"accept: application/json^\" ^\r\n  --data-raw ^\"^{^\\^\"a^\\^\":1^}^\"";
        let p = parse(cmd).unwrap();
        assert_eq!(p.url, "https://x.com/api");
        assert_eq!(p.headers[0], h("accept", "application/json"));
        assert_eq!(p.body, r#"{"a":1}"#);
        assert_eq!(p.method, "POST");
    }

    #[test]
    fn powershell_backtick_continuation() {
        let p = parse("curl.exe https://x.com `\n  -H \"X-Id: 7\"").unwrap();
        assert_eq!(p.url, "https://x.com");
        assert_eq!(p.headers, vec![h("X-Id", "7")]);
    }

    #[test]
    fn ansi_c_quotes() {
        let p = parse("curl https://x.com --data-raw $'{\"a\":\"it\\'s\"}'").unwrap();
        assert_eq!(p.body, r#"{"a":"it's"}"#);
    }

    #[test]
    fn get_flag_moves_data_to_query_and_user_auth() {
        let p =
            parse("curl -G https://x.com/s -d q=rust --data-urlencode 'name=a b' -u ana:secreto")
                .unwrap();
        assert_eq!(p.method, "GET");
        assert_eq!(p.url, "https://x.com/s?q=rust&name=a%20b");
        assert_eq!(p.body, "");
        assert_eq!(
            p.headers,
            vec![h("Authorization", "Basic YW5hOnNlY3JldG8=")]
        );
    }

    #[test]
    fn json_flag_and_head() {
        let p = parse("curl --json '{\"a\":1}' https://x.com").unwrap();
        assert_eq!(p.method, "POST");
        assert!(p.headers.contains(&h("Content-Type", "application/json")));
        assert_eq!(parse("curl -I https://x.com").unwrap().method, "HEAD");
    }

    #[test]
    fn ignored_options_and_errors() {
        let p = parse("curl -o out.txt --max-time 5 https://x.com").unwrap();
        assert_eq!(p.ignored, vec!["-o out.txt", "--max-time 5"]);
        assert!(parse("wget https://x.com").is_err());
        assert!(parse("curl -H 'Accept: x'").is_err());
        assert!(parse("curl 'https://x.com").is_err());
    }
}
