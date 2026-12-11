// SPDX-License-Identifier: MIT OR Apache-2.0
//! Public install metadata. The worker handles shell navigations only; normal HTTP caching
//! continues to serve the verified release assets. No authenticated response is persisted.
use super::{Body, HeaderValue, Response, header, routes};
use serde_json::{Value, json};

const ICONS: [(&str, &str); 2] = [
    ("/erp/app-icon-192.png", "192x192"),
    ("/erp/app-icon-512.png", "512x512"),
];

pub(super) fn manifest(product: &str, custom_icon: bool, query: Option<&str>) -> Option<Response> {
    let mut surface = None;
    let mut start_path = None;
    for (key, value) in url::form_urlencoded::parse(query.unwrap_or_default().as_bytes()) {
        match &*key {
            "surface" if surface.is_none() => surface = Some(value),
            "start" if start_path.is_none() => start_path = Some(value),
            _ => return None,
        }
    }
    let (id, short_name, name, start) = match (surface.as_deref(), start_path.as_deref()) {
        (None, None) => (routes::ERP, product, product.to_owned(), routes::ERP),
        (Some(surface @ ("pos" | "restaurant")), Some(path))
            if path.len() <= 256
                && routes::page(path)
                && (path == routes::ERP || !path.strip_prefix("/erp/")?.contains('/')) =>
        {
            let (id, short) = if surface == "pos" {
                ("/erp?app=pos", "POS")
            } else {
                ("/erp?app=restaurant", "POS Restaurant")
            };
            (id, short, format!("{product} {short}"), path)
        }
        _ => return None,
    };
    let mut icons = Vec::<Value>::new();
    if !custom_icon {
        for (src, sizes) in ICONS {
            icons.push(json!({"src":src,"sizes":sizes,"type":"image/png","purpose":"any"}));
        }
    }
    icons.push(
        json!({"src":routes::BRAND_ICON_PATH,"sizes":"any","type":"image/svg+xml","purpose":"any"}),
    );
    let value = json!({"id":id,"name":name,"short_name":short_name,"start_url":start,
        "scope":"/erp","display":"standalone","background_color":"#ffffff","theme_color":"#193047",
        "icons":icons});
    Some(resource(
        "application/manifest+json",
        Body::from(value.to_string()),
    ))
}

fn resource(mime: &'static str, body: Body) -> Response {
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    response
}

pub(super) fn static_resource(path: &str) -> Option<Response> {
    match path {
        "/erp/service-worker.js" => {
            let mut worker = resource(
                "text/javascript; charset=utf-8",
                Body::from(include_str!("shell-worker.js")),
            );
            worker
                .headers_mut()
                .insert("service-worker-allowed", HeaderValue::from_static("/erp"));
            Some(worker)
        }
        "/erp/app-icon-192.png" => Some(resource(
            "image/png",
            Body::from(&include_bytes!("../../brand/app-192.png")[..]),
        )),
        "/erp/app-icon-512.png" => Some(resource(
            "image/png",
            Body::from(&include_bytes!("../../brand/app-512.png")[..]),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    async fn decoded(r: Response) -> Value {
        assert_eq!(r.status(), axum::http::StatusCode::OK);
        assert_eq!(
            r.headers()[header::CONTENT_TYPE],
            "application/manifest+json"
        );
        serde_json::from_slice(&axum::body::to_bytes(r.into_body(), 16_384).await.unwrap()).unwrap()
    }
    #[tokio::test]
    async fn shell_and_terminal_get_distinct_valid_launch_targets() {
        let shell = decoded(manifest("Example", false, None).unwrap()).await;
        assert_eq!(shell["id"], "/erp");
        assert_eq!(shell["start_url"], "/erp");
        assert_eq!(shell["name"], "Example");
        assert_eq!(shell["icons"].as_array().unwrap().len(), 3);
        let pos = decoded(
            manifest(
                "Example",
                true,
                Some("surface=pos&start=%2Ferp%2Fterminal-12"),
            )
            .unwrap(),
        )
        .await;
        assert_ne!(pos["id"], shell["id"]);
        assert_eq!(pos["start_url"], "/erp/terminal-12");
        assert_eq!(pos["icons"].as_array().unwrap().len(), 1);
        for start in [
            "https://elsewhere.example",
            "/erp/login",
            "/erp/action-1/record-2",
            "/erp/action-1%3Fcids%3D1",
        ] {
            assert!(
                manifest(
                    "Example",
                    false,
                    Some(&format!("surface=pos&start={start}"))
                )
                .is_none()
            );
        }
        assert!(manifest("Example", false, Some("start=/erp")).is_none());
    }

    #[test]
    fn only_the_worker_may_request_the_shell_scope() {
        let worker = static_resource("/erp/service-worker.js").unwrap();
        assert_eq!(worker.headers()["service-worker-allowed"], "/erp");
        assert_eq!(worker.headers()[header::CACHE_CONTROL], "private, no-cache");
        for (path, _) in ICONS {
            let icon = static_resource(path).unwrap();
            assert_eq!(icon.headers()[header::CONTENT_TYPE], "image/png");
            assert!(!icon.headers().contains_key("service-worker-allowed"));
        }
        assert!(static_resource("/erp/content/1").is_none());
    }
}
