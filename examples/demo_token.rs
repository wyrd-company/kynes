//! Signs the token the README's demo uses, with a throwaway key, in place of
//! the service: the issue's "Kynes release night" token for `t3-thread:lead`.
//!
//! `cargo run --example demo_token -- <dir>` writes `<dir>/token`, and
//! `<dir>/operators.json` with the public key as the service publishes it.

use kynes::token::{self, GrantEntry, PrivateKey, TokenRequest};
use time::{Duration, OffsetDateTime};

fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: demo_token <dir>"));
    let key = PrivateKey::new();
    let now = OffsetDateTime::now_utc();
    let request = TokenRequest {
        label: "Kynes release night".to_owned(),
        subject: "t3-thread:lead".parse().unwrap(),
        operator_choice: Some(true),
        grants: vec![
            GrantEntry { grant: "merge=wyrd-company/kynes".parse().unwrap(), delegable: true },
            GrantEntry { grant: "release=wyrd-company/kynes".parse().unwrap(), delegable: false },
        ],
        directives: vec!["Do not merge until CI is green".to_owned()],
        expires: Some(now + Duration::hours(24)),
    };
    let token = token::issue(&request, "boblangley", &key, now).unwrap();
    std::fs::write(dir.join("token"), format!("{}\n", token.as_str())).unwrap();
    let operators = serde_json::json!({ "boblangley": key.public().to_string() });
    std::fs::write(dir.join("operators.json"), operators.to_string()).unwrap();
}
