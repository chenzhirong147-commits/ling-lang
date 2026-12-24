#!/usr/bin/env python3
"""标准 MCP (Model Context Protocol) JSON-RPC 2.0 stdio 示例服务端（零第三方依赖）"""
import json
import sys

STOCK = {
    "灵语开发板": 42,
    "机械键盘": 15,
    "降噪耳机": 0,
}


def handle(msg):
    method = msg.get("method", "")
    req_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "ling-demo-mcp", "version": "0.5.0"},
            },
        }

    if method == "notifications/initialized":
        return None

    if method == "tools/list":
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "tools": [
                    {
                        "name": "query_stock",
                        "description": "按商品名查询实时库存数量",
                        "inputSchema": {
                            "type": "object",
                            "properties": {"商品": {"type": "string"}},
                            "required": ["商品"],
                        },
                    },
                    {
                        "name": "calc_discount",
                        "description": "计算商品折后价格",
                        "inputSchema": {
                            "type": "object",
                            "properties": {
                                "原价": {"type": "number"},
                                "折扣": {"type": "number"},
                            },
                            "required": ["原价", "折扣"],
                        },
                    },
                ]
            },
        }

    if method == "tools/call":
        name = params.get("name", "")
        args = params.get("arguments") or {}
        if name == "query_stock":
            item = str(args.get("商品", ""))
            qty = STOCK.get(item, -1)
            text = f"{item}当前库存：{qty}件" if qty >= 0 else f"未找到商品：{item}"
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"content": [{"type": "text", "text": text}]},
            }
        if name == "calc_discount":
            price = float(args.get("原价", 0))
            rate = float(args.get("折扣", 1.0))
            final_price = round(price * rate, 2)
            return {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {"content": [{"type": "text", "text": str(final_price)}]},
            }
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "result": {
                "isError": True,
                "content": [{"type": "text", "text": f"未知工具：{name}"}],
            },
        }

    return {
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {"code": -32601, "message": f"不支持的方法: {method}"},
    }


def main():
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except Exception:
            continue
        resp = handle(msg)
        if resp is not None:
            sys.stdout.write(json.dumps(resp, ensure_ascii=False) + "\n")
            sys.stdout.flush()


if __name__ == "__main__":
    main()
