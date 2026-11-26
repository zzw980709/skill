#!/usr/bin/env python3
"""只读查看 Apifox 项目 / 模块 / 目录结构，给 api-exporter 选择导入位置用。

用的是 Apifox 网页端的内部只读接口（个人访问令牌 afxp_ 可用），不是官方开放 API：
官方 API 只提供导入/导出，无法列目录。端点若变更，脚本会明确报错而不是返回空。

用法：
    export APIFOX_TOKEN='<个人访问令牌>'
    python3 apifox_tree.py                       # 列出有权限的项目
    python3 apifox_tree.py --project 3125022     # 列项目下的模块 + 目录树
    python3 apifox_tree.py --project 3125022 --module 8489951
    python3 apifox_tree.py --project 3125022 --json > tree.json
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import urllib.error
import urllib.request
from collections import Counter

BASE = "https://api.apifox.com"
API_VERSION = "2024-03-28"


class ApifoxError(RuntimeError):
    pass


def api(path: str, token: str) -> object:
    request = urllib.request.Request(
        BASE + path,
        headers={
            "Authorization": f"Bearer {token}",
            "X-Apifox-Api-Version": API_VERSION,
            "Accept": "application/json",
            # 默认的 Python-urllib UA 会被 WAF 静默拦截（200 空 body），必须显式指定
            "User-Agent": "curl/8.7.1",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            raw = response.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as err:
        raw = err.read().decode("utf-8", "replace")
        raise ApifoxError(f"HTTP {err.code} {path}: {raw[:300]}") from err
    except urllib.error.URLError as err:
        raise ApifoxError(f"请求 {path} 失败: {err.reason}") from err
    if not raw:
        raise ApifoxError(f"{path} 返回空响应（该端点可能对当前令牌不可用）")
    try:
        payload = json.loads(raw)
    except json.JSONDecodeError as err:
        raise ApifoxError(f"{path} 返回的不是 JSON: {raw[:200]}") from err
    if isinstance(payload, dict) and payload.get("success") is False:
        raise ApifoxError(
            f"{path} 失败: {payload.get('errorCode')} {payload.get('errorMessage')}"
        )
    return payload


def data_of(payload: object) -> list:
    if isinstance(payload, dict):
        value = payload.get("data")
        if isinstance(value, list):
            return value
        if value is None:
            return []
    return payload if isinstance(payload, list) else []


def fetch_tree(project: int, module: int, token: str) -> dict:
    folders = data_of(
        api(f"/api/v1/projects/{project}/api-detail-folders?moduleId={module}", token)
    )
    apis = data_of(api(f"/api/v1/projects/{project}/http-apis?moduleId={module}", token))
    counts = Counter(api_item.get("folderId") for api_item in apis)
    return {"folders": folders, "apiCount": len(apis), "counts": counts}


def render_tree(folders: list, counts: Counter, depth_limit: int) -> str:
    by_id = {folder["id"]: folder for folder in folders}
    children: dict[int, list] = {}
    for folder in folders:
        parent = folder.get("parentId") or 0
        children.setdefault(parent, []).append(folder)

    def total(folder_id: int, seen: set[int]) -> int:
        if folder_id in seen:
            return 0
        seen.add(folder_id)
        own = counts.get(folder_id, 0)
        return own + sum(total(child["id"], seen) for child in children.get(folder_id, []))

    lines: list[str] = []

    def walk(parent: int, prefix: str, depth: int) -> None:
        items = sorted(children.get(parent, []), key=lambda f: str(f.get("name", "")))
        for index, folder in enumerate(items):
            last = index == len(items) - 1
            branch = "└─ " if last else "├─ "
            folder_id = folder["id"]
            own = counts.get(folder_id, 0)
            nested = total(folder_id, set()) - own
            label = folder.get("name", "?")
            if folder.get("type") == "root":
                label += "  [根目录]"
            suffix = f"  ({own} 接口"
            suffix += f"，含子目录 {own + nested})" if nested else ")"
            lines.append(f"{prefix}{branch}{label}{suffix}  #{folder_id}")
            if depth < depth_limit:
                walk(folder_id, prefix + ("   " if last else "│  "), depth + 1)

    walk(0, "", 0)
    orphaned = [
        folder
        for folder in folders
        if folder.get("parentId")
        and folder["parentId"] not in by_id
        and folder.get("type") != "root"
    ]
    for folder in orphaned:
        lines.append(f"?? {folder.get('name')}  #{folder['id']} (parent 不存在)")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description="只读查看 Apifox 项目/模块/目录结构")
    parser.add_argument("--token", default=os.environ.get("APIFOX_TOKEN"), help="默认读 $APIFOX_TOKEN")
    parser.add_argument("--project", type=int, help="项目 ID；不传则列出有权限的项目")
    parser.add_argument("--module", type=int, help="只列指定模块")
    parser.add_argument("--depth", type=int, default=8, help="目录树最大深度（默认 8）")
    parser.add_argument("--json", action="store_true", help="输出 JSON，方便程序处理")
    args = parser.parse_args()

    if not args.token:
        print("缺少令牌：设置 $APIFOX_TOKEN 或传 --token", file=sys.stderr)
        return 2

    try:
        if not args.project:
            projects = data_of(api("/api/v1/user-projects", args.token))
            if args.json:
                print(json.dumps(projects, ensure_ascii=False, indent=2))
                return 0
            if not projects:
                print("当前令牌下没有项目")
                return 0
            for project in projects:
                print(
                    f"{project['id']:>9}  {project.get('name')}  "
                    f"(team {project.get('teamId')}, role {project.get('roleType')})"
                )
            print("\n下一步：--project <项目 ID>")
            return 0

        modules = data_of(api(f"/api/v1/projects/{args.project}/modules", args.token))
        if args.module:
            modules = [m for m in modules if m.get("id") == args.module]
            if not modules:
                print(f"项目 {args.project} 下没有模块 {args.module}", file=sys.stderr)
                return 1

        result = []
        for module in modules:
            tree = fetch_tree(args.project, module["id"], args.token)
            result.append(
                {
                    "module": {"id": module["id"], "name": module.get("name")},
                    "apiCount": tree["apiCount"],
                    "folders": [
                        dict(folder, apiCount=tree["counts"].get(folder["id"], 0))
                        for folder in tree["folders"]
                    ],
                }
            )

        if args.json:
            print(json.dumps({"project": args.project, "modules": result}, ensure_ascii=False, indent=2))
            return 0

        for entry in result:
            module = entry["module"]
            print(f"模块 {module['id']}  {module['name']}  ({entry['apiCount']} 接口)")
            print(
                render_tree(
                    entry["folders"],
                    Counter({f["id"]: f.get("apiCount", 0) for f in entry["folders"]}),
                    args.depth,
                )
            )
            print()
        return 0
    except ApifoxError as err:
        print(f"[apifox] {err}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
