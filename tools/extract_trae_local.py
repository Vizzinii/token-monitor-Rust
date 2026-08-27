"""提取 Trae 本地库真实 token 用量，生成 trae-local.json 静态快照。
用法: python extract_trae_local.py
输出: <TOKENMON_DATA_DIR 或 %APPDATA%\\tokenmon\\devices>\\trae-local.json
"""
import os, json, re, datetime, sqlcipher3.dbapi2 as db

DB_PATH = os.path.join(
    os.environ.get('APPDATA', r'C:\Users\Vizzini\AppData\Roaming'),
    'Trae', 'ModularData', 'ai-agent', 'database.db')
KEY = "x'3605f6691095a993f03d5009c918352ef5be31ae31e8f000212b81ff058da773'"
OUT = os.path.join(
    os.environ.get('TOKENMON_DATA_DIR', ''),
    'trae-local.json') if os.environ.get('TOKENMON_DATA_DIR') else os.path.join(
    os.environ.get('APPDATA', r'C:\Users\Vizzini\AppData\Roaming'),
    'tokenmon', 'devices', 'trae-local.json')

MODEL_RE = re.compile(r'"model"\s*:\s*"([a-z0-9._-]+)"')


def norm_ts(v):
    v = int(v or 0)
    if v <= 0:
        return None
    if v < 10 ** 11:  # 秒 → 毫秒
        v *= 1000
    return v


def main():
    print('DB:', DB_PATH)
    conn = db.connect(DB_PATH)
    conn.execute('PRAGMA key = "%s"' % KEY)
    rows = conn.execute(
        'SELECT session_id, created_at, token_usage, item_token_usage, messages '
        'FROM server_history_info').fetchall()
    conn.close()

    # 按会话记最后见过的模型；user/tool 行继承
    last_model = {}
    by_day = {}  # date -> {model: {input, output, messages}}
    model_total = {}  # model -> tokens
    for sid, created, tu, itu, msgs in rows:
        dt = norm_ts(created)
        if dt is None:
            continue
        day = datetime.datetime.fromtimestamp(dt / 1000).strftime('%Y-%m-%d')
        m = MODEL_RE.search(msgs or '')
        model = m.group(1) if m else last_model.get(sid, 'trae-local')
        if m:
            last_model[sid] = model
        tu = int(tu or 0)
        itu = int(itu or 0)
        if tu + itu == 0:
            continue
        d = by_day.setdefault(day, {})
        e = d.setdefault(model, {'input': 0, 'output': 0, 'messages': 0})
        e['input'] += tu
        e['output'] += itu
        if tu > 0:
            e['messages'] += 1
        t = model_total.setdefault(model, {'input': 0, 'output': 0, 'messages': 0})
        t['input'] += tu
        t['output'] += itu

    days = []
    total = {'input': 0, 'output': 0, 'messages': 0}
    for day in sorted(by_day):
        models = {}
        for model, e in sorted(by_day[day].items()):
            models[model] = {
                'tokens': e['input'] + e['output'],
                'input': e['input'],
                'output': e['output'],
                'messages': e['messages'],
            }
            total['input'] += e['input']
            total['output'] += e['output']
            total['messages'] += e['messages']
        d_tokens = sum(m['tokens'] for m in models.values())
        days.append({
            'date': day,
            'tokens': d_tokens,
            'input': sum(m['input'] for m in models.values()),
            'output': sum(m['output'] for m in models.values()),
            'cacheRead': 0,
            'cacheWrite': 0,
            'reasoning': 0,
            'messages': sum(m['messages'] for m in models.values()),
            'models': models,
        })

    snapshot = {
        'schemaVersion': 1,
        'client': 'trae',
        'source': 'Trae local ai-agent database (decrypted once, static)',
        'generatedAt': datetime.datetime.now().isoformat(timespec='seconds'),
        'totals': total,
        'days': days,
    }
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, 'w', encoding='utf-8') as f:
        json.dump(snapshot, f, ensure_ascii=False, indent=2)
    print('输出:', OUT)
    print('总 input=%d output=%d 合计=%d' % (total['input'], total['output'], total['input'] + total['output']))
    for d in days:
        print('  %s: %d tokens  %s' % (d['date'], d['tokens'], {k: v['tokens'] for k, v in d['models'].items()}))
    for model, e in sorted(model_total.items()):
        print('  model %s: %d tokens (in=%d out=%d)' % (model, e['input'] + e['output'], e['input'], e['output']))


if __name__ == '__main__':
    main()