//! Authenticated calls to one repository of a provider.

use base64::Engine;
use gittree_core::remote_url::{Provider, encode};
use gittree_core::{Error, Result};
use serde_json::Value;
use ureq::http::Method;

use super::model::{HostedRepository, User};
use crate::http::{HttpClient, Request, Response};

pub(super) struct Api<'a> {
    pub http: &'a dyn HttpClient,
    pub repository: &'a HostedRepository,
    pub token: String,
    /// The connected user.
    pub viewer: User,
}

pub(super) struct Answer {
    pub data: Value,
    response: Response,
}

impl Answer {
    /// Pagination of GitHub and GitLab.
    pub fn has_next_page(&self) -> bool {
        let link = self.response.header("link");
        let page = self.response.header("x-next-page");
        link.is_some_and(|link| link.contains("rel=\"next\""))
            || page.is_some_and(|page| !page.is_empty())
    }
}

impl Api<'_> {
    pub fn get(&self, path: &str) -> Result<Answer> {
        self.call(Method::GET, path, None)
    }

    pub fn post(&self, path: &str, body: Value) -> Result<Answer> {
        self.call(Method::POST, path, Some(body))
    }

    pub fn call(&self, method: Method, path: &str, body: Option<Value>) -> Result<Answer> {
        self.send(method, &format!("{}{path}", self.base()), body)
    }

    /// Calls an address outside the repository.
    pub fn send(&self, method: Method, url: &str, body: Option<Value>) -> Result<Answer> {
        let mut request = Request::new(method, url).header(
            "authorization",
            authorization(self.repository.provider, &self.token),
        );
        if let Some(body) = &body {
            request = request.json(body);
        }
        let response = self.http.send(request)?;
        Ok(Answer {
            data: read_json(&response)?,
            response,
        })
    }

    pub fn graphql(&self, query: &str, variables: Value) -> Result<Value> {
        let body = serde_json::json!({ "query": query, "variables": variables });
        let answer = self.send(Method::POST, "https://api.github.com/graphql", Some(body))?;
        match text(&answer.data, "/errors/0/message") {
            "" => Ok(answer.data["data"].clone()),
            message => Err(Error::rejected(message)),
        }
    }

    fn base(&self) -> String {
        let HostedRepository {
            owner_path, name, ..
        } = self.repository;
        match self.repository.provider {
            Provider::GitLab => format!(
                "https://gitlab.com/api/v4/projects/{}",
                encode(&format!("{owner_path}/{name}"))
            ),
            Provider::Azure => {
                let owner: Vec<String> = owner_path.split('/').map(encode).collect();
                format!(
                    "https://dev.azure.com/{}/_apis/git/repositories/{}",
                    owner.join("/"),
                    encode(name)
                )
            }
            Provider::GitHub | Provider::Bitbucket => {
                format!(
                    "https://api.github.com/repos/{}/{}",
                    encode(owner_path),
                    encode(name)
                )
            }
        }
    }
}

pub(super) fn authorization(provider: Provider, token: &str) -> String {
    match provider {
        Provider::Azure => {
            let encoded = base64::engine::general_purpose::STANDARD.encode(format!(":{token}"));
            format!("Basic {encoded}")
        }
        _ => format!("Bearer {token}"),
    }
}

/// The JSON of a successful answer, or the explanation of the provider.
pub(super) fn read_json(response: &Response) -> Result<Value> {
    let json = match response.body.trim() {
        "" => Some(Value::Null),
        body => serde_json::from_str::<Value>(body).ok(),
    };
    // Azure DevOps answers a wrong token with 203 and a sign-in page.
    if response.is_success() && response.status != 203 {
        return json.ok_or_else(|| Error::rejected("The provider sent an unexpected answer"));
    }
    let data = json.unwrap_or_default();
    let mut message = match (&data["message"], text(&data, "/error_description")) {
        (Value::String(message), _) => message.clone(),
        (Value::Null, "") => match text(&data, "/error") {
            "" => status_message(response.status),
            error => error.to_owned(),
        },
        (Value::Null, description) => description.to_owned(),
        (details, _) => details.to_string(),
    };
    // GitHub: "Validation Failed" alone does not say what is wrong.
    for error in items(&data["errors"]) {
        if let Some(detail) = error["message"].as_str() {
            message.push_str(&format!(" {detail}"));
        }
    }
    if response.header("x-ratelimit-remaining") == Some("0") {
        message.push_str(" The request limit of the provider was reached.");
    }
    Err(Error::rejected(message))
}

fn status_message(status: u16) -> String {
    match status {
        203 | 401 => "The provider refused the access token".to_owned(),
        403 => "The access token does not allow this action".to_owned(),
        404 => "Not found, or the access token cannot see it".to_owned(),
        status => format!("The provider answered with HTTP {status}"),
    }
}

/// Text at a JSON pointer; numbers are written out and anything else is "".
pub(super) fn text<'a>(value: &'a Value, pointer: &str) -> &'a str {
    value.pointer(pointer).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn owned(value: &Value, pointer: &str) -> String {
    match value.pointer(pointer) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// First text that is not empty.
pub(super) fn first(value: &Value, pointers: &[&str]) -> String {
    let mut texts = pointers.iter().map(|pointer| owned(value, pointer));
    texts.find(|text| !text.is_empty()).unwrap_or_default()
}

pub(super) fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// A list that must be there: anything else means that the call failed.
pub(super) fn list<'a>(value: &'a Value, pointer: &str) -> Result<&'a [Value]> {
    let list = value.pointer(pointer).and_then(Value::as_array);
    Ok(list.ok_or_else(|| Error::rejected("The provider sent an unexpected answer"))?)
}
