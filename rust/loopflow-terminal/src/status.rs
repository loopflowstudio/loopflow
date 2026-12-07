use base64::{engine::general_purpose::STANDARD, Engine};
use loopflow_model::program_status::{Kind, Records, Report, State};

pub(crate) fn decode(payload: &[u8]) -> Option<Report> {
    let payload = std::str::from_utf8(payload).ok()?;
    let mut state = None;
    let mut report = Report {
        state: State::Idle,
        id: None,
        kind: None,
        progress: None,
        app: None,
        title: None,
        msg: None,
    };
    for field in payload.split(':') {
        let (key, value) = field.split_once('=')?;
        match key {
            "state" if state.is_none() => {
                state = Some(match value {
                    "idle" => State::Idle,
                    "working" => State::Working,
                    "blocked" => State::Blocked,
                    "done" => State::Done,
                    "error" => State::Error,
                    "clear" => State::Clear,
                    _ => return None,
                });
            }
            "id" if report.id.is_none() => report.id = Some(value.to_owned()),
            "kind" if report.kind.is_none() => {
                report.kind = Some(match value {
                    "permission" => Kind::Permission,
                    "question" => Kind::Question,
                    "auth" => Kind::Auth,
                    _ => return None,
                });
            }
            "progress" if report.progress.is_none() => report.progress = Some(value.parse().ok()?),
            "app" if report.app.is_none() => report.app = Some(value.to_owned()),
            "title" if report.title.is_none() => report.title = Some(decode_text(value)?),
            "msg" if report.msg.is_none() => report.msg = Some(decode_text(value)?),
            _ => return None,
        }
    }
    let state = state?;
    // A clear is a command, so validate its fields as an idle record before
    // handing it to the reducer.
    if state != State::Clear {
        report.state = state;
    }
    let mut records = Records {
        seen: true,
        records: vec![report],
    };
    if !records.validate() {
        return None;
    }
    let mut report = records.records.pop()?;
    report.state = state;
    Some(report)
}

fn decode_text(value: &str) -> Option<String> {
    String::from_utf8(STANDARD.decode(value).ok()?).ok()
}
