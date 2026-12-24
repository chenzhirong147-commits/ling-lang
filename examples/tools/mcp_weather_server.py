import json
import sys

# 最小标准 MCP (Model Context Protocol) JSON-RPC 2.0 over stdio 服务端
WEATHER_DB = {
    "北京": "晴，12°C，微风，空气质量优",
    "上海": "多云，16°C，东南风 3 级",
    "深圳": "阵雨，23°C，湿度 82%",
}

def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        msg = json.loads(line)
        req_id = msg.get("id")
        method = msg.get("method")

        if method == "initialize":
            resp = {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "ling-mcp-weather", "version": "0.2.0"},
                },
            }
            print(json.dumps(resp, ensure_ascii=False), flush=True)
        elif method == "tools/call":
            params = msg.get("params") or {}
            args = params.get("arguments") or {}
            city = str(args.get("城市") or "北京")
            weather = WEATHER_DB.get(city, f"{city}：晴转多云，18°C")
            resp = {
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{"type": "text", "text": f"[MCP实时天气] {city}: {weather}"}]
                },
            }
            print(json.dumps(resp, ensure_ascii=False), flush=True)

if __name__ == "__main__":
    main()
