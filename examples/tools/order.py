import json
import sys
import time

# 模拟真实电商 ERP / 物流接口（从 stdin 读取 JSON 参数，stdout 输出结构化 JSON）
ORDERS_DB = {
    "20261223001": {
        "订单号": "20261223001",
        "商品": "降噪蓝牙耳机 Pro",
        "物流状态": "华东分拨中心滞留",
        "滞留天数": 5,
        "可赔付上限": 30,
    },
    "20261223999": {
        "订单号": "20261223999",
        "商品": "机械键盘 87 键",
        "物流状态": "已签收（外箱破损已登记）",
        "滞留天数": 0,
        "可赔付上限": 50,
    },
}

def main():
    raw = sys.stdin.read().strip()
    data = json.loads(raw) if raw else {}
    order_id = str(data.get("订单号") or (data.get("_args") or [""])[0]).strip()
    time.sleep(0.15)  # 模拟 150ms 数据库/ERP 网络查询延迟

    record = ORDERS_DB.get(order_id, {
        "订单号": order_id or "未知",
        "商品": "未知商品",
        "物流状态": "未查到物流记录",
        "滞留天数": 0,
        "可赔付上限": 0,
    })
    print(json.dumps(record, ensure_ascii=False))

if __name__ == "__main__":
    main()
