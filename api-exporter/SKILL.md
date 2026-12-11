---
name: api-exporter
description: 静态扫描 Spring Boot Java 源码，列出或筛选端点、生成 OpenAPI 3.0 JSON，并按用户要求同步 Apifox。适用于导出全部或指定接口、查找后端端点及导入 Apifox；生成可阅读的 HTML 对接文档使用 api-doc-html。
---

# api-exporter

Static scan of Spring Boot source → OpenAPI 3.0 → Apifox import.
tree-sitter based: never start the app, never needs a classpath or Maven/Gradle.

The CLI source ships inside this skill at `tool/`; all paths below are relative to this skill's directory.

## 1. Build the CLI (once)

```bash
cd <skill-dir>/tool && cargo build --release
```

The binary lands at `<skill-dir>/tool/target/release/api-exporter`. Rebuild when `tool/src/` is newer than the binary. Export a shorthand for the rest of the session:

```bash
BIN=<skill-dir>/tool/target/release/api-exporter
"$BIN" --project <target-project> --list
```

- `<target-project>`: any Spring Boot project with `src/main/java` (e.g. `../sample-spring-project`). Ask which project when several are near.
- The tool only reads the target project; it writes there just when you leave `--out` at its default.

## 2. Discover before filtering

```bash
"$BIN" --project <target-project> --list
```

Prints `#  方法  路径  分组  处理器  摘要`. Copy only the method and path into `--include` (for example, `GET /user/{id}`), not the full table row.
`--list` never writes files; combine it with filters to preview an export first.

## 3. Select the specified interfaces

`--include <spec>` (repeatable, OR-ed) and `--exclude <spec>` (wins over include):

| spec | matches |
| --- | --- |
| `path:/user/{id}`、`/user/**` | exact path, or glob with `*`/`**`/`?` |
| `controller:<类名关键词>` | controller simple name / FQN (substring, case-insensitive) |
| `tag:<分组关键词>` | `@Api(tags)` / `@ApiOperation(tags)` group (substring, case-insensitive) |
| `http:GET` | HTTP method |
| `name:<方法名关键词>` | Java method name / operationId (substring, case-insensitive) |
| `GET /user/{id}` | HTTP method + path, i.e. exactly one endpoint |
| `GET` | bare HTTP method, same as `http:GET` |

Rules that bite:

- **Quote any spec containing `*`** — zsh expands it before the tool sees it: `--include 'path:/user/**'`.
- A path spec without wildcards is an **exact match**; a prefix needs `/**` (`/user` matches only `/user`; `/user/**` also matches `/user` and everything below).
- Long lists: `--endpoints-file endpoints.txt`, one spec per line, `#` comments allowed.
- Legacy `--include-tag <tag>` still works, same as `--include tag:<tag>`.

## 4. Generate and verify

```bash
"$BIN" --project <target-project> --dry-run --profile dev \
  --include 'path:/order/**' --exclude 'http:DELETE' \
  --out /tmp/openapi.json
```

- Always pass `--dry-run` for file-only generation: the CLI reads `APIFOX_TOKEN` and `APIFOX_PROJECT_ID` from the environment and otherwise may push automatically. This flag still writes the output file.
- Default output: `<project>/build/apifox/openapi.json`; pass `--out` when the target repo must stay clean.
  `--out` takes a file path, or a directory (existing, or ending with `/`) to write `<dir>/openapi.json`; missing directories are created.
- Read the summary block: `接口数量` is the count **after** filtering, plus `数据模型`, `context-path`, `servers`. Zero interfaces requires checking filters, source root and scanner support — go back to `--list`, and do not claim a complete export.
- `context-path` / `port` are read from `src/main/resources/**/application{-profile}.*`; override with `--profile`, `--context-path`, `--port`, `--base-url`.
- Verify the document before shipping:

```bash
python3 <skill-dir>/scripts/check_document.py /tmp/openapi.json
```

It reports paths/operations/schemas and fails on dangling `$ref`, duplicate `operationId`, missing 2xx responses, or path parameters not in the path template.

## 5. Push to Apifox

Only when the user asked for Apifox (plain 生成/导出 means generate the file only). First generate with `--dry-run`, verify that document and inspect the target project, filters and merge mode. Reuse those same export arguments for the push:

```bash
"$BIN" --project <target-project> --out /tmp/openapi.json \
  --include 'path:/order/**' \
  --apifox-project <id> --apifox-module <id> --apifox-mode AUTO_MERGE \
  [--apifox-folder <id>] [--apifox-branch <id>] \
  [--apifox-folder-template '{project}/{module}']
```

- Prefer an existing `$APIFOX_TOKEN`; do not echo credentials or place a real token in logged commands. Token: `--apifox-token` or `$APIFOX_TOKEN`; project: `--apifox-project` or `$APIFOX_PROJECT_ID`. Both are required, otherwise it just writes the file.
- Modes: `AUTO_MERGE` (default, matches by method+path), `OVERWRITE_EXISTING`, `KEEP_EXISTING`, `CREATE_NEW`.
- `--delete-unmatched` deletes remote endpoints/models missing from the scan. Use only with explicit authorization for that deletion; a subset export can make unrelated remote endpoints look unmatched.
- If a push fails, inspect the failure before retrying. Do not blindly repeat `CREATE_NEW` or destructive imports, which may duplicate or delete resources.
- `--dry-run` skips the push but still writes the file.
- Success: `[apifox] HTTP 200 | 新增接口 …`; failure: `[error] 推送失败: …` with the raw response body — usually a bad token, project id, or folder id.

### 先看目标目录（只读）

官方开放 API 不能列目录。用个人令牌跑只读脚本看项目/模块/目录树，再决定导入位置：

```bash
APIFOX_TOKEN=... python3 <skill-dir>/scripts/apifox_tree.py                    # 列出有权限的项目
APIFOX_TOKEN=... python3 <skill-dir>/scripts/apifox_tree.py --project 3125022  # 模块 + 目录树 + 接口数
APIFOX_TOKEN=... python3 <skill-dir>/scripts/apifox_tree.py --project 3125022 --module 8489951 --depth 2
```

脚本读的是 Apifox 网页端内部只读接口（`/api/v1/user-projects`、`/api/v1/projects/{id}/modules`、`/api/v1/projects/{id}/api-detail-folders`），不是官方开放 API，端点可能变化；失败会明确报错。拿到模块 ID 后导入时加 `--apifox-module <id>`，目录 ID 仍可用 `--apifox-folder <id>`。

### 自动识别目录（推荐）

Apifox 导入时会按目录路径自动创建/复用多级目录，所以不需要先查目录 ID，也不需要手动建目录：

- 不传 `--apifox-folder-template`：Apifox 用 `tags[0]` 作为目录名（本工具默认把 `@Api(tags)` 或控制器类名写进 `tags`）。
- 传 `--apifox-folder-template '<模板>'`：每个 operation 写入 `x-apifox-folder`，它优先于 `tags`，支持 `a/b/c` 多级目录。

| 占位符 | 含义 | 示例 |
| --- | --- | --- |
| `{project}` | 被扫描项目的目录名 | `spain-retail-backend` |
| `{tag}` | `@Api(tags)`，没有则控制器类名 | `订单管理` |
| `{module}` | 控制器包名去掉 `controller`/`web`/`interfaces` 等结构段后的业务模块 | `order` |
| `{controller}` | 控制器类名 | `OrderController` |
| `{context}` | `context-path` 转成的目录名（`/v2` → `v2`，`/api/v1` → `api-v1`） | `v2` |
| `{package}` | 控制器完整包名（`.` → `/`） | `com/demo/order/web` |
| `{path}` | 接口路径（去掉首尾 `/`） | `admin/orders/{id}` |

选择模板：

- 源码有业务含义的 `@Api(tags)`（中文分组）→ `'{project}/{tag}'`。
- 没有 `@Api` 标签、但按业务包分层（`order`/`user`/`payment`）→ `'{project}/{module}'`，目录最干净。
- Apifox 项目里已经有同名目录树 → 用与现有目录完全一致的模板，导入即复用，不会重复建目录。
- 只想要一级目录 → `'{tag}'` 或 `'{module}'`。
- 同一模块里按版本分目录（`/v2`、`/v3`，目录名就是 `v2`、`v3`）→ `'{context}/{tag}'`：`context-path=/v2` 的项目（如 altamira）自动进 `v2/...`，`/v3` 的项目（如 operation）自动进 `v3/...`，不用手工判断版本。

用户只说要“自动导入到对应目录”、没指定层级时：先用 `--list` 看「分组」列——是业务名（中文、非 `*Controller`）就选 `'{project}/{tag}'`，否则选 `'{project}/{module}'`；拿不准就先 `--dry-run` 把 `x-apifox-folder` 打出来给用户确认。

规则与注意：

- 用模板时 CLI 自动把 `updateFolderOfChangedEndpoint` 设为 true，重导时已有接口也会移动到模板对应的目录；不用模板则保持 Apifox 默认（已有接口不移动）。
- `--apifox-folder <id>` 仍可作为根目录与模板组合；不确定相对关系时，只用一个。
- `/` 是目录分隔符；`@Api(tags = "订单/管理")` 会生成两级目录，这是 Apifox 的既定行为。
- 官方开放 API 只能导入/导出，**不能列目录**；目录树用 `scripts/apifox_tree.py`（个人令牌、只读）查看，或直接从源码推导。
- Apifox 在**整个模块**内按 `method + path` 匹配接口，不区分目录。同一路径在 `v2`、`v3` 都存在时，导入 v3 会把 v2 的那条挪到 v3（模板会打开 `updateFolderOfChangedEndpoint`）。两个版本都要保留时先确认；需要真正的版本隔离就把版本拆成不同模块，而不是不同目录。
- 推送前先 `--dry-run --out /tmp/openapi.json`，确认 `x-apifox-folder` 的分层符合预期，再真正推送。
- 模板写错（未知占位符）会原样保留在目录名里，便于发现；空段和多余 `/` 会被忽略。

## Gotchas

- Static analysis is not runtime verification. Scanner limitations, parse failures and incomplete schemas must be disclosed; do not invent missing types or claim all runtime routes were found.

- 嵌套 DTO 的组件名是 `Outer_Inner`（如 `PaymentActivityGroupResponse_OrderProduct`），避免与同包顶层同名类冲突。重导 Apifox 会新增这类模型，旧的同名残缺模型需人工确认是否清理。

- Nothing matched after filtering: path specs are exact — retry with `--list` and `'path:/prefix/**'`.
- `ResponseEntity<Object>` and friends produce no response schema unless the method carries `@ApiResponse(response = X.class)` — expected, not a bug.
- Full flag table, import options, and what the scanner does/does not recognize: [references/cli.md](references/cli.md).
- `tool/` is a snapshot of the api-exporter project; keep both in sync when either side changes.
