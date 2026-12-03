#!/usr/bin/env python3
"""Analyze Chrome traceEvents JSON with only the Python standard library."""

import argparse
from collections import Counter, defaultdict
import heapq
import json
import math
import re
import sys


CATEGORIES = {
    **dict.fromkeys(('FunctionCall', 'EvaluateScript', 'v8.compile', 'EventDispatch',
                     'TimerFire', 'FireAnimationFrame'), 'Script'),
    'UpdateLayoutTree': 'Style', 'Layout': 'Layout',
    **dict.fromkeys(('Paint', 'PrePaint', 'RasterTask'), 'Paint'),
    **dict.fromkeys(('CompositeLayers', 'UpdateLayer'), 'Rendering'),
    **dict.fromkeys(('MinorGC', 'MajorGC', 'V8.GCScavenger',
                     'V8.GCIncrementalMarking'), 'GC'),
}
MAX_CACHED_INTERVALS = 400000

GPU_THREAD_PREFIXES = ('CrGpuMain', 'Compositor', 'CompositorTileWorker', 'Chrome_ChildIOThread')
FRAME_EVENTS = ('BeginFrame', 'DrawFrame', 'Commit')


def events(path):
    """Incrementally decode the top-level traceEvents array, irrespective of formatting."""
    decoder = json.JSONDecoder()
    with open(path, encoding='utf-8-sig') as stream:
        buf, pos, eof = '', 0, False

        whitespace = re.compile(r'\s*').match

        def space():
            nonlocal buf, pos, eof
            while True:
                pos = whitespace(buf, pos).end()
                if pos < len(buf) or eof:
                    return
                buf, pos = stream.read(1048576), 0
                eof = not buf

        def value():
            nonlocal buf, pos, eof
            space()
            while True:
                try:
                    result, end = decoder.raw_decode(buf, pos)
                    pos = end
                    return result
                except json.JSONDecodeError:
                    if eof:
                        raise ValueError('Invalid or truncated JSON') from None
                    chunk = stream.read(1048576)
                    buf = buf[pos:] + chunk
                    pos = 0
                    eof = not chunk

        def expect(char):
            nonlocal pos
            space()
            if pos >= len(buf) or buf[pos] != char:
                raise ValueError('Invalid trace JSON structure')
            pos += 1

        expect('{')
        while True:
            space()
            if pos < len(buf) and buf[pos] == '}':
                break
            key = value()
            expect(':')
            if key == 'traceEvents':
                expect('[')
                space()
                if pos < len(buf) and buf[pos] == ']':
                    return
                while True:
                    try:
                        event, pos = decoder.raw_decode(buf, pos)
                    except json.JSONDecodeError:
                        event = value()
                    if not isinstance(event, dict):
                        raise ValueError('traceEvents must contain objects')
                    yield event
                    pos = whitespace(buf, pos).end()
                    if pos == len(buf):
                        space()
                    if pos < len(buf) and buf[pos] == ']':
                        return
                    if pos >= len(buf) or buf[pos] != ',':
                        raise ValueError('Invalid trace JSON structure')
                    pos += 1
                    pos = whitespace(buf, pos).end()
                    if pos == len(buf):
                        space()
            value()
            space()
            if pos < len(buf) and buf[pos] == '}':
                break
            expect(',')
        raise ValueError('Missing traceEvents array')


def number(value):
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(value)


def interval_event(e):
    ts, phase, dur = e.get('ts'), e.get('ph'), e.get('dur')
    if not number(ts):
        return None
    if phase == 'X' and number(dur) and dur > 0:
        kind, end_or_phase = 0, ts + dur
    elif phase in ('B', 'E'):
        kind, end_or_phase = 1, phase
    else:
        return None
    name = e.get('name', '')
    args = e.get('args', {}) or {}
    data = args.get('data', {}) or {}
    fn = str(data.get('functionName', '')) if name == 'FunctionCall' and phase != 'E' else ''
    url = str(data.get('url', '')) if name == 'FunctionCall' and phase != 'E' else ''
    line = data.get('lineNumber', '') if name == 'FunctionCall' and phase != 'E' else ''
    col = data.get('columnNumber', '') if name == 'FunctionCall' and phase != 'E' else ''
    return (ts, kind, end_or_phase, name, fn, url, line, col)


def analyze(path):
    threads, task_time = set(), defaultdict(float)
    seen, late, cached = set(), set(), {}
    cache_count, caching = 0, True
    bounds = {}
    # Additional tracking
    all_thread_bounds = {}  # (pid, tid) -> (first_ts, last_ts)
    all_thread_busy = defaultdict(float)  # (pid, tid) -> busy duration
    thread_names = {}  # (pid, tid) -> thread name
    frame_events = []  # list of (ts, name) for frame events
    other_events = defaultdict(lambda: [0, 0])  # name -> [count, total_duration]
    layout_sources = defaultdict(lambda: [0, 0])  # source_key -> [count, total_duration]
    function_details = defaultdict(lambda: [0, 0, set()])  # fn -> [count, total_duration, set of (url,line,col)]
    for e in events(path):
        key = (e.get('pid'), e.get('tid'))
        if e.get('ph') == 'M' and e.get('name') == 'thread_name':
            tname = e.get('args', {}).get('name', '')
            thread_names[key] = tname
            if tname == 'CrRendererMain':
                threads.add(key)
                if key in seen:
                    late.add(key)
        ts, dur = e.get('ts'), e.get('dur')
        phase = e.get('ph')
        complete = phase == 'X' and number(dur) and dur > 0
        if phase != 'M' and number(ts):
            seen.add(key)
            finish = ts + dur if complete else ts
            first, last = bounds.get(key, (math.inf, -math.inf))
            bounds[key] = (min(first, ts), max(last, finish))
            # Track all thread bounds for busy%
            f, l = all_thread_bounds.get(key, (math.inf, -math.inf))
            all_thread_bounds[key] = (min(f, ts), max(l, finish))
            if complete:
                all_thread_busy[key] += dur
        if e.get('name') == 'RunTask' and complete:
            task_time[key] += dur
        if caching and key in threads and key not in late:
            item = interval_event(e)
            if item is not None:
                cached.setdefault(key, []).append(item)
                cache_count += 1
                if cache_count > MAX_CACHED_INTERVALS:
                    cached.clear()
                    caching = False
    if not threads:
        raise ValueError('No renderer main thread or valid timed trace window')
    selected = min(threads, key=lambda k: (-task_time[k], str(k)))
    start, end = bounds.get(selected, (math.inf, -math.inf))
    if not start < end:
        raise ValueError('No renderer main thread or valid timed trace window')
    if caching and selected not in late:
        raw = cached.pop(selected, [])
        cached.clear()
    else:
        cached.clear()
        raw = []
        for e in events(path):
            if (e.get('pid'), e.get('tid')) == selected:
                item = interval_event(e)
                if item is not None:
                    raw.append(item)
    raw.sort(key=lambda x: x[0])
    intervals, stack, unmatched = [], [], 0
    for ts, kind, end_or_phase, name, fn, url, line, col in raw:
        if kind == 0:
            intervals.append((ts, end_or_phase, name, fn, url, line, col))
        elif end_or_phase == 'B':
            stack.append((ts, name, fn, url, line, col))
        elif stack:
            begin, begin_name, begin_fn, begin_url, begin_line, begin_col = stack.pop()
            if ts > begin:
                intervals.append((begin, ts, begin_name, begin_fn, begin_url, begin_line, begin_col))
            else:
                unmatched += 1
        else:
            unmatched += 1
    unmatched += len(stack)
    totals, functions = Counter(), defaultdict(lambda: [0, 0])
    layout_count, layout_time, long_tasks = 0, 0, []
    points = []
    for i, (begin, finish, name, fn, url, line, col) in enumerate(intervals):
        duration = finish - begin
        points.append((begin, 1, i))
        points.append((finish, 0, i))
        if name == 'UpdateLayoutTree':
            layout_count += 1
            layout_time += duration
            # Track layout source
            source_key = f'{fn}@{url}:{line}:{col}' if fn else f'{name}@{url}:{line}:{col}'
            layout_sources[source_key][0] += 1
            layout_sources[source_key][1] += duration
        if name == 'FunctionCall':
            functions[fn][0] += 1
            functions[fn][1] += duration
            function_details[fn][0] += 1
            function_details[fn][1] += duration
            if url or line or col:
                function_details[fn][2].add((url, str(line), str(col)))
        if name == 'RunTask' and duration > 50000:
            long_tasks.append((duration, begin - start))
        # Track "Other events" breakdown
        if name not in CATEGORIES and name not in ('RunTask',):
            other_events[name][0] += 1
            other_events[name][1] += duration
        # Track frame events
        if name in FRAME_EVENTS:
            frame_events.append((ts, name))
    points.sort()
    heap, active = [], set()
    previous = start
    for timestamp, is_begin, i in points:
        while heap and heap[0][2] not in active:
            heapq.heappop(heap)
        category = CATEGORIES.get(intervals[heap[0][2]][2], 'Other events') if heap else 'No event'
        totals[category] += timestamp - previous
        if is_begin:
            active.add(i)
            begin, finish, _, _, _, _, _ = intervals[i]
            heapq.heappush(heap, (-begin, finish, i))
        else:
            active.discard(i)
        previous = timestamp
    totals['No event'] += end - previous

    # Compute GPU thread busy%
    gpu_busy_list = []
    for key, (first, last) in all_thread_bounds.items():
        tname = thread_names.get(key, '')
        if any(tname.startswith(p) for p in GPU_THREAD_PREFIXES):
            total = last - first if last > first else 0
            busy = all_thread_busy.get(key, 0)
            busy_pct = (busy / total * 100) if total > 0 else 0
            gpu_busy_list.append((tname, key[0], key[1], total, busy, busy_pct))
    gpu_busy_list.sort(key=lambda x: -x[5])

    # Frame rate analysis
    frame_events.sort()
    frame_count = len(frame_events)
    fps = frame_count / ((end - start) / 1_000_000) if end > start else 0
    # Count frame event types
    frame_type_count = Counter(name for _, name in frame_events)

    # UpdateLayoutTree per frame
    layout_per_frame = layout_count / frame_count if frame_count > 0 else 0

    return locals()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('trace', help='Chrome JSON trace file')
    args = parser.parse_args()
    try:
        r = analyze(args.trace)
    except (OSError, ValueError, TypeError, AttributeError) as exc:
        print('Cannot analyze trace: ' + str(exc), file=sys.stderr)
        return 1
    ms = lambda us: f'{us / 1000:.2f}'
    window = r['end'] - r['start']
    print(f"Trace window: {ms(window)} ms; CrRendererMain pid:tid {r['selected'][0]}:{r['selected'][1]} ({len(r['threads'])} candidates; maximum sum of complete RunTask wall durations)")
    print('Exclusive wall time (latest-starting active synchronous event; ties: earliest end; not CPU time):')
    for name, value in r['totals'].most_common():
        print(f'  {name}: {ms(value)} ms ({100 * value / window:.1f}%)')
    print(f"UpdateLayoutTree: {r['layout_count']} events, {ms(r['layout_time'])} ms inclusive wall; {ms(r['totals']['Style'])} ms exclusive wall")
    print(f"Frames: {r['frame_count']} events, {r['fps']:.1f} fps, {r['layout_per_frame']:.1f} UpdateLayoutTree per frame")
    print('Frame event types:')
    for name, count in r['frame_type_count'].most_common():
        print(f'  {name}: {count}')
    print('FunctionCall frequency (anonymous labels, inclusive wall; names and locations suppressed):')
    ranked = sorted(r['functions'].values(), key=lambda x: (-x[0], -x[1]))
    for i, (count, duration) in enumerate(ranked[:10], 1):
        print(f'  F{i}: {count} calls, {ms(duration)} ms inclusive')
    print('FunctionCall top-10 by self-time (functionName @ url:line:col):')
    fn_ranked = sorted(r['function_details'].items(), key=lambda x: (-x[1][1], -x[1][0]))[:10]
    for i, (fn, (count, duration, locs)) in enumerate(fn_ranked, 1):
        loc_str = ', '.join(f'{u}:{l}:{c}' for u, l, c in sorted(locs)) if locs else '-'
        print(f'  {i}. {fn} @ {loc_str}: {count} calls, {ms(duration)} ms inclusive')
    print('Other events breakdown (top-15 by time):')
    other_ranked = sorted(r['other_events'].items(), key=lambda x: -x[1][1])[:15]
    for name, (count, duration) in other_ranked:
        print(f'  {name}: {count} events, {ms(duration)} ms ({100 * duration / window:.1f}%)')
    print('GPU thread busy%:')
    for tname, pid, tid, total, busy, busy_pct in r['gpu_busy_list']:
        print(f'  {tname} (pid:{pid} tid:{tid}): {ms(busy)} / {ms(total)} ms = {busy_pct:.1f}%')
    print('UpdateLayoutTree sources (top-10):')
    layout_ranked = sorted(r['layout_sources'].items(), key=lambda x: -x[1][1])[:10]
    for source, (count, duration) in layout_ranked:
        print(f'  {source}: {count} events, {ms(duration)} ms')
    tasks = sorted(r['long_tasks'], reverse=True)
    print(f'Long RunTask intervals (>50 ms inclusive wall): {len(tasks)}; longest 10:')
    for duration, offset in tasks[:10]:
        print(f'  +{ms(offset)} ms: {ms(duration)} ms')
    print(f"Unmatched/zero-length B/E events ignored: {r['unmatched']}")
    print('CPU time is not calculated; inclusive event durations can overlap and must not be summed as exclusive time.')
    return 0


if __name__ == '__main__':
    sys.exit(main())
