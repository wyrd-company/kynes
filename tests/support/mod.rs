//! Holding HTTP exchanges to `docs/specifications/http-api.openapi.yml`: the route, the status and the schemas of the request and response bodies.

#![allow(dead_code)]

pub mod ssh;

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::Value;

/// The OpenAPI document.
pub struct OpenApi {
    doc: Value,
}

const METHODS: [&str; 5] = ["get", "post", "put", "delete", "patch"];

impl OpenApi {
    pub fn load() -> OpenApi {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/specifications/http-api.openapi.yml");
        let text = std::fs::read_to_string(&path).unwrap();
        OpenApi { doc: serde_saphyr::from_str(&text).expect("the OpenAPI document parses") }
    }

    fn paths(&self) -> &serde_json::Map<String, Value> {
        self.doc["paths"].as_object().expect("the document has paths")
    }

    /// Every documented method and path, written `GET /api/me`.
    pub fn endpoints(&self) -> BTreeSet<String> {
        self.paths()
            .iter()
            .flat_map(|(path, item)| {
                METHODS.iter().filter(|method| item.get(**method).is_some()).map(move |method| format!("{} {path}", method.to_uppercase()))
            })
            .collect()
    }

    /// Every documented method and path that takes a request body, also one that says it is empty.
    pub fn endpoints_with_a_body(&self) -> BTreeSet<String> {
        let has_body = |endpoint: &String| {
            let (method, path) = endpoint.split_once(' ').unwrap();
            self.paths()[path][method.to_lowercase()].get("requestBody").is_some()
        };
        self.endpoints().into_iter().filter(has_body).collect()
    }

    /// The documented paths.
    pub fn path_templates(&self) -> Vec<String> {
        self.paths().keys().cloned().collect()
    }

    /// Whether this operation lists the named shared parameter.
    pub fn has_parameter(&self, method: &str, path: &str, parameter: &str) -> bool {
        let reference = format!("#/components/parameters/{parameter}");
        self.paths()[path][method.to_ascii_lowercase()]["parameters"]
            .as_array()
            .is_some_and(|parameters| parameters.iter().any(|parameter| parameter["$ref"] == reference))
    }

    /// The operations marked with the `session` security scheme.
    pub fn session_endpoints(&self) -> BTreeSet<String> {
        self.secured_endpoints("session")
    }

    /// The operations marked with the `client` security scheme.
    pub fn agent_endpoints(&self) -> BTreeSet<String> {
        self.secured_endpoints("client")
    }

    fn secured_endpoints(&self, wanted: &'static str) -> BTreeSet<String> {
        self.paths()
            .iter()
            .flat_map(|(path, item)| {
                METHODS.iter().filter_map(move |method| {
                    let operation = item.get(*method)?;
                    let secured =
                        operation["security"].as_array().is_some_and(|schemes| schemes.iter().any(|scheme| scheme.get(wanted).is_some()));
                    secured.then(|| format!("{} {path}", method.to_uppercase()))
                })
            })
            .collect()
    }

    /// The documented path that `path` is an instance of, preferring the one with the most literal segments, as the router does whatever the method.
    fn template(&self, path: &str) -> Option<String> {
        let segments: Vec<&str> = path.split('/').collect();
        self.paths()
            .keys()
            .filter_map(|template| {
                let parts: Vec<&str> = template.split('/').collect();
                if parts.len() != segments.len() {
                    return None;
                }
                let mut literal = 0;
                for (part, segment) in parts.iter().zip(&segments) {
                    if part.starts_with('{') && part.ends_with('}') {
                        if segment.is_empty() {
                            return None;
                        }
                    } else if part == segment {
                        literal += 1;
                    } else {
                        return None;
                    }
                }
                Some((literal, template.clone()))
            })
            .max()
            .map(|(_, template)| template)
    }

    fn resolve<'a>(&'a self, value: &'a Value) -> &'a Value {
        match value.get("$ref").and_then(Value::as_str) {
            Some(reference) => {
                let pointer = reference.strip_prefix('#').expect("a local reference");
                self.resolve(self.doc.pointer(pointer).unwrap_or_else(|| panic!("{reference} is not in the document")))
            }
            None => value,
        }
    }

    /// Validates `instance` against `schema`, a schema from the document whose references point into it.
    pub fn validate(&self, schema: &Value, instance: &Value) -> Result<(), String> {
        let mut schema = schema.clone();
        if let Value::Object(object) = &mut schema {
            object.insert("components".to_owned(), self.doc["components"].clone());
        }
        let validator =
            jsonschema::draft202012::options().should_validate_formats(true).build(&schema).map_err(|error| error.to_string())?;
        let errors: Vec<String> = validator.iter_errors(instance).map(|error| format!("{error} at {}", error.instance_path())).collect();
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }

    /// The schema of a component, such as `Error`.
    pub fn schema(&self, name: &str) -> Value {
        self.doc["components"]["schemas"][name].clone()
    }

    /// Checks one exchange: the route is documented for the method (or the service answered 404 or 405 with an `Error`, or 401 under `/api/agent/`), the status is documented for the operation, the response body has the documented shape, and a request body the service accepted has the documented shape.
    pub fn check(
        &self,
        method: &str,
        uri: &str,
        request: Option<&Value>,
        status: u16,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<(), String> {
        let method = method.to_lowercase();
        let path = uri.split('?').next().unwrap_or_default();
        let what = format!("{} {uri} answered {status}", method.to_uppercase());
        let template = self.template(path).filter(|template| self.paths()[template].get(&method).is_some());
        let Some(template) = template else {
            if status != 404 && status != 405 && !(status == 401 && path.starts_with("/api/agent/")) {
                return Err(format!("{what}, but the route is not documented"));
            }
            let body: Value = serde_json::from_slice(body).map_err(|_| format!("{what} without a JSON body"))?;
            return self.validate(&self.schema("Error"), &body).map_err(|error| format!("{what}: {error}"));
        };
        let operation = &self.paths()[&template][&method];
        let responses = &operation["responses"];
        let response = match responses.get(status.to_string()) {
            Some(response) => self.resolve(response),
            None if status >= 500 && responses.get("default").is_some() => self.resolve(&responses["default"]),
            None => return Err(format!("{what}, which {} {template} does not document", method.to_uppercase())),
        };
        match response.pointer("/content/application~1json/schema") {
            Some(schema) => {
                if !content_type.is_some_and(|content_type| content_type.starts_with("application/json")) {
                    return Err(format!("{what} with the content type {content_type:?}, not JSON"));
                }
                let body: Value = serde_json::from_slice(body).map_err(|_| format!("{what} with a body that is not JSON"))?;
                self.validate(schema, &body)
                    .map_err(|error| format!("{what} with a body that does not match the document: {error}\n{body}"))?;
            }
            None if !body.is_empty() => return Err(format!("{what} with a body the document does not define")),
            None => {}
        }
        if (200..300).contains(&status)
            && let Some(request) = request
        {
            let Some(request_body) = operation.get("requestBody").map(|body| self.resolve(body)) else {
                return Err(format!("{what} and took a body that {} {template} does not define", method.to_uppercase()));
            };
            let schema = request_body.pointer("/content/application~1json/schema").expect("a JSON request body");
            self.validate(schema, request).map_err(|error| format!("{what} for a request that does not match the document: {error}"))?;
        }
        Ok(())
    }
}
