//! `botctl` is the command a bot types in its shell to reach ZevBot: its routines, its files, its
//! teammates and the owner. Every command becomes one `Request` to the local server, so any
//! harness that can run a shell can use it.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

const USAGE: &str = r#"Usage: botctl <command>

Routines (work you repeat on a schedule)
  routines                                   show yours
  routine add "<name>" "<when>" "<task>"     start one
  routine pause <id>                         stop it for now
  routine resume <id>                        let it run again
  routine rm <id>                            remove it for good

  <when> is a cron line in the server's own time zone: minute, hour, day, month, weekday.
    0 8 * * *        each morning at 8
    30 18 * * 5      Fridays at half past six
    */20 * * * *     three times an hour
  At that time the task arrives as a message, and what you answer is posted to the owner.
  Tell the owner in everyday words when it will run, and check that it is what they meant.

Files
  share <file>                               give a workspace file to the owner
  file replace <file> <new version>          ask to overwrite a file
  file delete <file>                         ask to remove a file

Mail (read only, once Gmail is connected)
  gmail list [search]                        find messages
  gmail get <id>                             open one

People
  bots                                       who is on the team
  ask "<bot>" "<message>"                    ask a teammate and print the answer
  handoff "<what you need>"                  let the owner use your screen, and wait for them
  handoff --continue "<what you need>"       tell the owner, but carry on

ask and handoff wait for somebody: allow the command ten minutes. An answer that comes later
than that reaches you as a new message."#;

/// One call to the server, and the words to print when only its success matters.
#[derive(Debug, PartialEq)]
struct Request {
    method: &'static str,
    path: String,
    body: Option<Value>,
    done: Option<String>,
}

impl Request {
    fn new(method: &'static str, path: impl Into<String>) -> Self {
        Self { method, path: path.into(), body: None, done: None }
    }
    fn with(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }
    fn then_say(mut self, words: impl Into<String>) -> Self {
        self.done = Some(words.into());
        self
    }
}

/// The request a command line stands for; None when it is not a command.
fn request(me: &str, words: &[&str]) -> Option<Request> {
    let (topic, rest) = words.split_first()?;
    let mine = |what: &str| format!("/api/bots/{me}/{what}");
    match *topic {
        "routines" if rest.is_empty() => Some(Request::new("GET", mine("routines"))),
        "routine" => routine(rest, mine("routines")),
        "file" => {
            let body = match rest {
                ["replace", target, draft] => json!({"operation": "replace", "path": target, "draft": draft}),
                ["delete", target] => json!({"operation": "delete", "path": target}),
                _ => return None,
            };
            Some(Request::new("POST", mine("workspace-actions")).with(body))
        }
        "gmail" => {
            let body = match rest {
                ["list"] => json!({"operation": "list"}),
                ["list", search] => json!({"operation": "list", "query": search}),
                ["get", id] => json!({"operation": "get", "id": id}),
                _ => return None,
            };
            Some(Request::new("POST", "/api/gmail").with(body))
        }
        "share" => {
            let [file] = rest else { return None };
            let request = Request::new("POST", mine("files/publish")).with(json!({"path": file}));
            Some(request.then_say("Shared: it shows in the chat."))
        }
        "bots" if rest.is_empty() => Some(Request::new("GET", "/api/bots")),
        "ask" => {
            let [teammate, question] = rest else { return None };
            Some(Request::new("POST", "/api/ask").with(json!({"from": me, "to": teammate, "text": question})))
        }
        "handoff" => {
            let mut body = json!({"from": me});
            match rest {
                ["--continue", need] => {
                    body["text"] = json!(need);
                    body["wait"] = json!(false);
                }
                [need] => body["text"] = json!(need),
                _ => return None,
            }
            Some(Request::new("POST", "/api/handoff").with(body))
        }
        _ => None,
    }
}

fn routine(words: &[&str], all: String) -> Option<Request> {
    let one = |id: &str| format!("/api/routines/{id}");
    Some(match words {
        ["list"] => Request::new("GET", all),
        ["add", name, when, task] => Request::new("POST", all)
            .with(json!({"name": name, "cron": when, "instruction": task}))
            .then_say(format!("Routine \"{name}\" is set ({when}).")),
        ["pause", id] => Request::new("PATCH", one(id)).with(json!({"enabled": false})).then_say("Paused."),
        ["resume", id] => Request::new("PATCH", one(id)).with(json!({"enabled": true})).then_say("Running again."),
        ["rm" | "delete", id] => Request::new("DELETE", one(id)).then_say("Removed."),
        _ => return None,
    })
}

/// Where the server is and who is calling, from the environment every run gets.
struct Server {
    host: String,
    token: String,
}

impl Server {
    fn from_env() -> Result<Self, String> {
        let read = |key| std::env::var(key).map_err(|_| format!("{key} is not set: botctl works only in a bot's own run."));
        let address = read("BOT_API")?;
        let host = address.strip_prefix("http://").unwrap_or(&address).trim_end_matches('/').to_owned();
        Ok(Self { host, token: read("BOT_TOKEN")? })
    }

    fn call(&self, request: &Request) -> Result<String, String> {
        let (status, answer) = self.exchange(request).map_err(|e| format!("ZevBot did not answer: {e}"))?;
        if status / 100 == 2 {
            return Ok(request.done.clone().unwrap_or(answer));
        }
        let reason = serde_json::from_str::<Value>(&answer).ok().and_then(|v| v["error"].as_str().map(str::to_owned));
        Err(format!("{} (HTTP {status})", reason.unwrap_or(answer)))
    }

    /// HTTP/1.0 closes the connection after the answer, which is all the protocol this needs.
    fn exchange(&self, request: &Request) -> std::io::Result<(u16, String)> {
        let body = request.body.as_ref().map(Value::to_string).unwrap_or_default();
        // Sent in one piece, so the server never answers while a part of it is still under way.
        let whole = format!(
            "{} {} HTTP/1.0\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            request.method, request.path, self.host, self.token, body.len(),
        );
        let mut line = TcpStream::connect(&self.host)?;
        line.write_all(whole.as_bytes())?;

        let mut reader = BufReader::new(line);
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let status = header.split(' ').nth(1).and_then(|code| code.parse().ok()).unwrap_or(0);
        loop {
            header.clear();
            if reader.read_line(&mut header)? == 0 || header.trim_end().is_empty() {
                break;
            }
        }
        let mut answer = String::new();
        reader.read_to_string(&mut answer)?;
        Ok((status, answer))
    }
}

fn main() -> std::process::ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(|w| w.as_str()).collect();
    let me = std::env::var("BOT_ID").unwrap_or_default();
    let Some(request) = request(&me, &words) else {
        println!("{USAGE}");
        return std::process::ExitCode::SUCCESS;
    };
    match Server::from_env().and_then(|server| server.call(&request)) {
        Ok(answer) => {
            println!("{answer}");
            std::process::ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("Error: {problem}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_become_requests() {
        let list = request("b1", &["routines"]).unwrap();
        assert_eq!((list.method, list.path.as_str()), ("GET", "/api/bots/b1/routines"));
        assert_eq!(request("b1", &["routine", "list"]), Some(list));
        let add = request("b1", &["routine", "add", "News", "0 8 * * *", "Say \"hi\"\n"]).unwrap();
        assert_eq!(add.body.unwrap()["instruction"], "Say \"hi\"\n");
        let pause = request("b1", &["routine", "pause", "r1"]).unwrap();
        assert_eq!((pause.path.as_str(), &pause.body.unwrap()["enabled"]), ("/api/routines/r1", &json!(false)));
        let quiet = request("b1", &["handoff", "--continue", "Sign in"]).unwrap().body.unwrap();
        assert_eq!(quiet, json!({"from": "b1", "text": "Sign in", "wait": false}));
        assert!(request("b1", &["handoff", "Sign in"]).unwrap().body.unwrap().get("wait").is_none());
        for wrong in [&[][..], &["help"], &["routine", "add", "News"], &["ask", "Writer"], &["bots", "x"]] {
            assert!(request("b1", wrong).is_none(), "{wrong:?}");
        }
    }

    #[test]
    fn reads_the_answer_and_the_reason_of_a_refusal() {
        for (reply, expected) in [
            ("HTTP/1.0 200 OK\r\nA: b\r\n\r\n[1]", Ok("[1]".to_string())),
            ("HTTP/1.0 403 No\r\n\r\n{\"error\":\"Say \\\"please\\\"\"}", Err("Say \"please\" (HTTP 403)".to_string())),
        ] {
            let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let host = door.local_addr().unwrap().to_string();
            let server = std::thread::spawn(move || {
                let (mut line, _) = door.accept().unwrap();
                let mut seen = [0; 1024];
                let n = line.read(&mut seen).unwrap();
                line.write_all(reply.as_bytes()).unwrap();
                String::from_utf8_lossy(&seen[..n]).into_owned()
            });
            let answer = Server { host, token: "t".into() }.call(&Request::new("GET", "/api/bots"));
            assert_eq!(answer, expected);
            assert!(server.join().unwrap().starts_with("GET /api/bots HTTP/1.0\r\n"));
        }
    }
}
