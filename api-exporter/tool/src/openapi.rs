//! 把 [`Endpoint`] 序列化为 OpenAPI 3.0.3 文档（`serde_json::Value`）。

use std::collections::{BTreeMap, BTreeSet, HashSet};

use serde_json::{json, Map, Value};

use crate::model::{Body, Endpoint, Location};
use crate::schema::SchemaBuilder;

pub struct OpenApiConfig {
    pub title: String,
    pub version: String,
    pub server_url: String,
    pub context_path: String,
    pub prepend_context_path: bool,
    /// 写入 `x-apifox-folder` 的目录模板；`None` 时保持 Apifox 默认的 tag 分组行为。
    pub folder_template: Option<String>,
    /// `{project}` 占位符的值（通常是项目目录名）。
    pub project_name: String,
}

pub fn generate(endpoints: &[Endpoint], schema: &SchemaBuilder, config: &OpenApiConfig) -> Value {
    let mut root = Map::new();
    root.insert("openapi".into(), json!("3.0.3"));
    root.insert(
        "info".into(),
        json!({ "title": config.title, "version": config.version }),
    );
    root.insert("servers".into(), json!([{ "url": config.server_url }]));

    let mut tags: BTreeSet<String> = BTreeSet::new();
    for endpoint in endpoints {
        if let Some(tag) = &endpoint.tag {
            if !tag.is_empty() {
                tags.insert(tag.clone());
            }
        }
    }
    if !tags.is_empty() {
        let tag_list: Vec<Value> = tags.iter().map(|t| json!({ "name": t })).collect();
        root.insert("tags".into(), Value::Array(tag_list));
    }

    let mut paths: BTreeMap<String, Value> = BTreeMap::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for endpoint in endpoints {
        let path = if config.prepend_context_path {
            join_context(&config.context_path, &endpoint.path)
        } else {
            endpoint.path.clone()
        };
        let method: String = endpoint.http_method.to_lowercase();
        if !seen.insert((path.clone(), method.clone())) {
            continue;
        }
        let entry = paths.entry(path).or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(map) = entry {
            let folder = render_folder_template(
                config.folder_template.as_deref(),
                endpoint,
                &config.project_name,
                &config.context_path,
            );
            map.insert(method, operation(endpoint, folder.as_deref()));
        }
    }
    let paths_value = Value::Object(paths.into_iter().collect());
    // 接口被筛掉后，只保留仍被导出接口引用到的数据模型
    let kept = referenced_schemas(&paths_value, schema.components());
    root.insert("paths".into(), paths_value);

    let mut components = Map::new();
    let schemas: Map<String, Value> = schema
        .components()
        .iter()
        .filter(|(name, _)| kept.contains(name.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    components.insert("schemas".into(), Value::Object(schemas));
    root.insert("components".into(), Value::Object(components));

    Value::Object(root)
}

/// 从 `paths` 出发，沿 `$ref` 传递闭包收集所有被引用到的组件名。
fn referenced_schemas(paths: &Value, components: &BTreeMap<String, Value>) -> BTreeSet<String> {
    let mut needed = BTreeSet::new();
    let mut queue: Vec<String> = Vec::new();
    collect_refs(paths, &mut queue);
    while let Some(name) = queue.pop() {
        if !needed.insert(name.clone()) {
            continue;
        }
        if let Some(schema) = components.get(&name) {
            collect_refs(schema, &mut queue);
        }
    }
    needed
}

fn collect_refs(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get("$ref") {
                if let Some(name) = reference.strip_prefix("#/components/schemas/") {
                    out.push(name.to_string());
                }
            }
            for child in map.values() {
                collect_refs(child, out);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_refs(child, out);
            }
        }
        _ => {}
    }
}

fn operation(endpoint: &Endpoint, folder: Option<&str>) -> Value {
    let mut op = Map::new();
    // Apifox 导入时优先使用 x-apifox-folder，缺失时才回退到 tags[0]。
    if let Some(folder) = folder {
        op.insert("x-apifox-folder".into(), json!(folder));
    }
    if let Some(tag) = &endpoint.tag {
        if !tag.is_empty() {
            op.insert("tags".into(), json!([tag]));
        }
    }
    if let Some(summary) = &endpoint.summary {
        if !summary.is_empty() {
            op.insert("summary".into(), json!(summary));
        }
    }
    if let Some(description) = &endpoint.description {
        if !description.is_empty() {
            op.insert("description".into(), json!(description));
        }
    }
    if !endpoint.operation_id.is_empty() {
        op.insert("operationId".into(), json!(endpoint.operation_id));
    }
    if endpoint.deprecated {
        op.insert("deprecated".into(), json!(true));
    }

    let parameters: Vec<Value> = endpoint
        .params
        .iter()
        .filter(|p| p.location != Location::FormData)
        .map(|p| {
            let mut param = Map::new();
            param.insert("name".into(), json!(p.name));
            param.insert("in".into(), json!(p.location.as_str()));
            param.insert("required".into(), json!(p.location == Location::Path || p.required));
            if let Some(description) = &p.description {
                if !description.is_empty() {
                    param.insert("description".into(), json!(description));
                }
            }
            param.insert("schema".into(), p.schema.clone());
            if let Some(example) = &p.example {
                param.insert("example".into(), json!(example));
            }
            Value::Object(param)
        })
        .collect();
    if !parameters.is_empty() {
        op.insert("parameters".into(), Value::Array(parameters));
    }

    if let Some(body) = &endpoint.body {
        op.insert("requestBody".into(), request_body(body));
    }

    let mut ok = Map::new();
    ok.insert("description".into(), json!("成功"));
    if let Some(schema) = &endpoint.response_schema {
        if !schema.as_object().map(|o| o.is_empty()).unwrap_or(true) {
            ok.insert(
                "content".into(),
                json!({ "application/json": { "schema": schema } }),
            );
        }
    }
    op.insert("responses".into(), json!({ "200": Value::Object(ok) }));

    Value::Object(op)
}

fn request_body(body: &Body) -> Value {
    let schema = if body.content_type == "application/json" {
        body.schema.clone().unwrap_or_else(|| json!({}))
    } else {
        let mut properties = Map::new();
        let mut required = Vec::new();
        for field in &body.form_fields {
            properties.insert(field.name.clone(), field.schema.clone());
            if field.required {
                required.push(json!(field.name));
            }
        }
        let mut schema = json!({ "type": "object", "properties": properties });
        if !required.is_empty() {
            schema["required"] = Value::Array(required);
        }
        schema
    };
    let mut content_entry = Map::new();
    content_entry.insert("schema".into(), schema);
    let mut content = Map::new();
    content.insert(body.content_type.clone(), Value::Object(content_entry));
    let mut result = Map::new();
    result.insert("required".into(), json!(body.required));
    result.insert("content".into(), Value::Object(content));
    Value::Object(result)
}

fn join_context(context_path: &str, path: &str) -> String {
    if context_path.is_empty() || context_path == "/" {
        return path.to_string();
    }
    if path.is_empty() || path == "/" {
        return context_path.to_string();
    }
    format!("{context_path}{path}")
}

/// 展开 `--apifox-folder-template`，得到写入 `x-apifox-folder` 的目录路径。
///
/// 占位符：
/// * `{project}` 项目目录名
/// * `{tag}` 分组（`@Api(tags)` 或控制器类名）
/// * `{controller}` 控制器类名
/// * `{package}` 控制器包名（`.` 转 `/`）
/// * `{module}` 业务模块：包名去掉 `controller`/`web`/`interfaces` 等结构段后的最后一段
/// * `{context}` context-path 转成的目录名（`/v2` -> `v2`），用来区分同一服务的版本目录
/// * `{path}` 接口路径（去掉首尾 `/`）
///
/// 多级目录用 `/` 分隔，空段会被丢弃；未知占位符原样保留，便于发现拼写错误。
fn render_folder_template(
    template: Option<&str>,
    endpoint: &Endpoint,
    project_name: &str,
    context_path: &str,
) -> Option<String> {
    let template = template?;
    let package = controller_package(endpoint);
    let tag = endpoint.tag.as_deref().unwrap_or("");

    let mut rendered = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        rendered.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            rendered.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let key = &after[..end];
        let replacement = match key {
            "project" => Some(project_name.to_string()),
            "tag" => Some(tag.to_string()),
            "controller" => Some(endpoint.controller.clone()),
            "package" => Some(package.replace('.', "/")),
            "module" => Some(module_of_package(package).to_string()),
            "context" => Some(context_segment(context_path)),
            "path" => Some(endpoint.path.trim_matches('/').to_string()),
            _ => None,
        };
        match replacement {
            Some(value) => rendered.push_str(&value),
            None => {
                rendered.push('{');
                rendered.push_str(key);
                rendered.push('}');
            }
        }
        rest = &after[end + 1..];
    }
    rendered.push_str(rest);

    let folder = rendered
        .split('/')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    if folder.is_empty() {
        None
    } else {
        Some(folder)
    }
}

/// context-path 转成单级目录名：`/v2` -> `v2`，`/api/v1` -> `api-v1`。
fn context_segment(context_path: &str) -> String {
    context_path.trim_matches('/').replace('/', "-")
}

fn controller_package(endpoint: &Endpoint) -> &str {
    endpoint
        .controller_fqn
        .rsplit_once('.')
        .map(|(pkg, _)| pkg)
        .unwrap_or("")
}

/// 从控制器包名猜业务模块：去掉 `.../interfaces/controller`、`.../web` 这类结构段，
/// 取剩下的最后一段。例如 `com.demo.order.interfaces.controller` -> `order`。
fn module_of_package(package: &str) -> &str {
    const STRUCTURAL: &[&str] = &[
        "controller",
        "controllers",
        "web",
        "rest",
        "api",
        "apis",
        "interfaces",
        "interface",
        "endpoint",
        "endpoints",
        "http",
    ];
    let mut parts: Vec<&str> = package.split('.').filter(|s| !s.is_empty()).collect();
    while let Some(last) = parts.last() {
        if STRUCTURAL.iter().any(|s| last.eq_ignore_ascii_case(s)) {
            parts.pop();
        } else {
            break;
        }
    }
    parts.last().copied().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn endpoint(tag: &str, path: &str) -> Endpoint {
        Endpoint {
            controller: "OrderController".into(),
            controller_fqn: "com.demo.order.OrderController".into(),
            tag: Some(tag.into()),
            path: path.into(),
            ..Default::default()
        }
    }

    fn render(template: &str, ep: &Endpoint) -> Option<String> {
        render_folder_template(Some(template), ep, "demo-service", "")
    }

    fn render_ctx(template: &str, ep: &Endpoint, context: &str) -> Option<String> {
        render_folder_template(Some(template), ep, "demo-service", context)
    }

    #[test]
    fn folder_template_basic() {
        assert_eq!(
            render("{project}/{tag}", &endpoint("订单管理", "/orders")),
            Some("demo-service/订单管理".into())
        );
    }

    #[test]
    fn folder_template_package_and_path() {
        assert_eq!(
            render("{package}/{path}", &endpoint("订单", "/api/orders/list")),
            Some("com/demo/order/api/orders/list".into())
        );
        assert_eq!(
            render("{module}/{tag}", &endpoint("订单", "/orders")),
            Some("order/订单".into())
        );
    }

    #[test]
    fn module_skips_structural_segments() {
        let mut ep = endpoint("订单", "/orders");
        ep.controller_fqn = "com.demo.shop.order.interfaces.controller.OrderController".into();
        assert_eq!(module_of_package(controller_package(&ep)), "order");
        ep.controller_fqn = "com.demo.user.web.UserController".into();
        assert_eq!(module_of_package(controller_package(&ep)), "user");
        ep.controller_fqn = "OrderController".into();
        assert_eq!(module_of_package(controller_package(&ep)), "");
    }

    #[test]
    fn folder_template_is_normalized() {
        // 空段丢弃，首尾斜杠不参与目录名
        assert_eq!(
            render("  /{tag}//{controller}/  ", &endpoint("订单", "/orders")),
            Some("订单/OrderController".into())
        );
    }

    #[test]
    fn folder_template_context_version() {
        let ep = endpoint("管理员", "/admin/customer");
        assert_eq!(
            render_ctx("{context}/{tag}", &ep, "/v2"),
            Some("v2/管理员".into())
        );
        assert_eq!(
            render_ctx("{context}/{tag}", &ep, "/api/v1/"),
            Some("api-v1/管理员".into())
        );
        assert_eq!(render_ctx("{context}/{tag}", &ep, ""), Some("管理员".into()));
    }

    #[test]
    fn unknown_placeholder_is_kept() {
        assert_eq!(
            render("{unknown}/{tag}", &endpoint("订单", "/orders")),
            Some("{unknown}/订单".into())
        );
    }

    #[test]
    fn empty_template_or_empty_result_is_none() {
        let ep = endpoint("订单", "/orders");
        assert_eq!(render_folder_template(None, &ep, "demo", ""), None);
        assert_eq!(render("{tag}", &endpoint("", "/orders")), None);
    }

    #[test]
    fn operation_carries_x_apifox_folder() {
        let op = operation(&endpoint("订单", "/orders"), Some("demo-service/订单"));
        assert_eq!(op["x-apifox-folder"], json!("demo-service/订单"));
        let op = operation(&endpoint("订单", "/orders"), None);
        assert!(op.get("x-apifox-folder").is_none());
    }
}
