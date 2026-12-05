use axum::Router;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "src/app/dist"]
struct Dist;

const INDEX: &str = "index.html";

pub fn router() -> Router {
    Router::new().fallback(serve_spa)
}

async fn serve_spa(method: Method, uri: Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let name = clean_path(uri.path());
    let nested_index = format!("{name}/{INDEX}");
    let file = [name.as_str(), nested_index.as_str(), INDEX]
        .into_iter()
        .find_map(|n| Dist::get(n).map(|f| (n, f)));
    match file {
        Some((_, file)) => {
            let mime = file.metadata.mimetype().to_string();
            ([(header::CONTENT_TYPE, mime)], file.data.into_owned()).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn clean_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    if parts.is_empty() {
        INDEX.to_string()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_path_cases() {
        for (input, want) in [
            ("/", "index.html"),
            ("", "index.html"),
            ("/assets/app.js", "assets/app.js"),
            ("//a//b/", "a/b"),
            ("/a/../../etc/passwd", "etc/passwd"),
        ] {
            assert_eq!(clean_path(input), want, "{input}");
        }
    }
}
