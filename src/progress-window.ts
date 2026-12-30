import './style.css';
import './progress.css';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow, LogicalSize } from '@tauri-apps/api/window';
import { checkbox, flushPreferences, initializePreferences, preferences } from './preferences';
import { displayPath, parentFolder, type Compression } from './compression';
import { chooseCompression, suggest } from './quick-options';
import { requestPassword } from './dialogs';
import { bytes, e, eta, name } from './format';

type Outcome = { path: string; bytes: number; files: number };
type Progress = { completed: number; total: number; elapsed: number; file: string };
type OpenRequest = { paths: string[]; action: string };
type Task = { sources: string[]; options: boolean } | { path: string; layout: 'here' | 'named' };

const appWindow = getCurrentWindow();
const root = document.querySelector<HTMLDivElement>('#app')!;
const compress = appWindow.label === 'compress';
const title = compress ? '압축하기' : '압축 풀기';
const verb = compress ? '압축' : title;
const autoKey = compress ? 'compressAutoClose' : 'extractAutoClose';
const folderKey = compress ? 'compressOpenFolder' : 'extractOpenFolder';
document.querySelector('.ex-titlebar-page')!.textContent = title;
document.title = `DalZip ${title}`;

const queue: Task[] = [];
let active: Task | undefined;
let activeName = '';
let running: AbortController | undefined;
let executing = false;
let closing = false;
let configuring = false;
let folderOpened = false;
let result: Outcome | undefined;
let countdown: ReturnType<typeof setInterval> | undefined;

function resize() {
    const scale = { normal: 1, large: 15 / 13, larger: 17 / 13 }[preferences.textSize];
    const [width, height] = configuring ? [408, 356] : [360, 208];
    return appWindow.setSize(new LogicalSize(Math.ceil(width * scale), Math.ceil(height * scale)));
}

function notify(message: string) {
    const notice = document.querySelector<HTMLElement>('#notice')!;
    notice.textContent = message;
    notice.hidden = false;
    setTimeout(() => { notice.hidden = true; }, 5500);
}

function setName(value: string) {
    activeName = value;
    void appWindow.setTitle(`${title} - ${value}`).catch(() => {});
}

function renderRunning() {
    const layout = active && 'layout' in active ? (active.layout === 'named' ? '새 폴더에 압축 풀기' : '현재 폴더에 압축 풀기') : '';
    root.innerHTML = `<main class="extract-shell">
        <div class="ex-title-row"><span class="ex-spinner"></span><div>
            <h1 title="${e(activeName)}">${e(activeName || title)}</h1>${layout ? `<p>${layout}</p>` : ''}
        </div><strong class="ex-percent">0%</strong></div>
        <div class="ex-track" role="progressbar" aria-label="${title}" aria-valuenow="0"><span></span></div>
        <div class="ex-meta"><span class="truncate" id="ex-file">준비 중…</span><span id="ex-size">0 B</span></div>
        <div class="ex-meta"><span id="ex-speed"></span><span id="ex-queue"></span></div>
        <div class="ex-actions"><button class="button" data-action="cancel">취소</button></div>
    </main>`;
    updateQueueCount();
}

function updateQueueCount() {
    const label = root.querySelector('#ex-queue');
    if (label) label.textContent = queue.length ? `대기 ${queue.length}개` : '';
}

// Preserve focus and pointer capture on Cancel when updates arrive during a click.
function updateProgress(p: Progress) {
    const percent = p.total ? Math.min(100, p.completed / p.total * 100) : 0;
    const speed = p.elapsed ? p.completed / p.elapsed : 0;
    const remaining = p.total > p.completed && speed ? eta((p.total - p.completed) / speed) : '';
    const track = root.querySelector<HTMLElement>('.ex-track')!;
    track.setAttribute('aria-valuenow', percent.toFixed(0));
    track.querySelector('span')!.style.width = `${percent}%`;
    root.querySelector('.ex-percent')!.textContent = `${percent.toFixed(0)}%`;
    const file = root.querySelector<HTMLElement>('#ex-file')!;
    file.textContent = file.title = p.file || '준비 중…';
    root.querySelector('#ex-size')!.textContent = bytes(p.completed) + (p.total ? ' / ' + bytes(p.total) : '');
    root.querySelector('#ex-speed')!.textContent = (speed ? bytes(speed) + '/s' : '') + (remaining ? ' · 남은 시간 ' + remaining : '');
}

function statusHeading(status: string, ok: boolean) {
    return `<div class="ex-title-row"><span class="ex-badge ${ok ? 'ok' : 'error'}">${ok ? '✓' : '!'}</span>
        <h1>${verb} ${status}</h1><span class="truncate" title="${e(activeName)}">${e(activeName)}</span></div>`;
}

function renderDone(outcome: Outcome) {
    const path = e(displayPath(outcome.path));
    root.innerHTML = `<main class="extract-shell" aria-live="polite">
        ${statusHeading('완료', true)}
        <p>${outcome.files.toLocaleString()}개 ${compress ? '항목' : '파일'} · ${bytes(outcome.bytes)}</p>
        <p class="ex-path truncate" title="${path}">${path}</p>
        <div class="ex-options">
            <label>${checkbox(autoKey, 'auto-close')} 자동 닫기 (<span id="seconds">3</span>초)</label>
            <label>${checkbox(folderKey, 'open-folder')} 폴더 자동 열기</label>
        </div>
        <div class="ex-actions"><button class="button primary" data-action="open">${folderOpened ? '다시 열기' : '폴더 열기'}</button><button class="button" data-action="close">닫기</button></div>
    </main>`;
}

function renderError(message: string, cancelled = false) {
    root.innerHTML = `<main class="extract-shell" role="alert">
        ${statusHeading(cancelled ? '취소' : '실패', false)}
        <p class="ex-error">${e(message)}</p>
        <div class="ex-actions"><button class="button primary" data-action="retry" ${active ? '' : 'disabled'}>다시 시도</button><button class="button" data-action="close">닫기</button></div>
    </main>`;
}

function scheduleClose() {
    clearInterval(countdown);
    const seconds = document.querySelector('#seconds');
    if (!seconds) return;
    seconds.textContent = '3';
    if (!preferences[autoKey] || !result || running || queue.length || closing) return;
    let remaining = 3;
    countdown = setInterval(() => {
        seconds.textContent = String(--remaining);
        if (!remaining) void requestClose();
    }, 1000);
}

async function openResult(outcome: Outcome) {
    const path = compress ? parentFolder(outcome.path) : outcome.path;
    try {
        await invoke('open_folder', { path });
        if (result === outcome) {
            folderOpened = true;
            const button = root.querySelector('[data-action="open"]');
            if (button) button.textContent = '다시 열기';
        }
    } catch (error) { notify(String(error)); }
}

async function cancel() {
    if (!running || running.signal.aborted) return;
    running.abort();
    document.querySelector<HTMLDialogElement>('dialog[open]')?.close('cancel');
    if (executing) {
        const button = root.querySelector<HTMLButtonElement>('[data-action="cancel"]')!;
        button.disabled = true;
        button.textContent = '취소 중…';
        await invoke('cancel_job').catch(error => notify(String(error)));
    }
}

async function requestClose() {
    clearInterval(countdown);
    closing = true;
    if (running) { await cancel(); return; }
    await flushPreferences();
    await invoke('close_progress_window').catch(() => appWindow.destroy());
}

async function execute(command: string, args: Record<string, unknown>) {
    executing = true;
    try { return await invoke<Outcome>(command, args); }
    finally { executing = false; }
}

async function runTask(task: Task, signal: AbortSignal) {
    if ('sources' in task) {
        const sources = task.sources;
        const output = await suggest(sources, 'zip');
        if (signal.aborted) return;
        let options: Compression | null = { output, level: 6, format: 'zip', password: null };
        if (task.options) {
            configuring = true;
            try {
                await resize();
                if (signal.aborted) return;
                options = await chooseCompression(root, sources, output, signal);
            } finally {
                configuring = false;
                await resize();
            }
        }
        if (!options || signal.aborted) return;
        setName(name(options.output));
        renderRunning();
        return execute('create_archive', { args: { sources, ...options, trashAfter: false } });
    }
    const limit = Number(localStorage.getItem('dalzip-limit') || 20);
    const limitGib = Number.isInteger(limit) && limit >= 1 && limit <= 2048 ? limit : 20;
    let password: string | null = null;
    while (!signal.aborted) {
        try {
            return await execute('extract_archive', { ...task, password, limitGib });
        } catch (error) {
            const message = String(error);
            if (signal.aborted || !/PASSWORD_REQUIRED|PASSWORD_INCORRECT/.test(message)) throw error;
            password = await requestPassword(message.includes('PASSWORD_INCORRECT'));
            if (password === null) return;
        }
    }
}

async function processQueue() {
    if (running || closing) return;
    while (queue.length) {
        clearInterval(countdown);
        result = undefined;
        folderOpened = false;
        active = queue.shift()!;
        setName(name('sources' in active ? active.sources[0] : active.path));
        running = new AbortController();
        renderRunning();
        try {
            result = await runTask(active, running.signal);
            if (result && !queue.length && !closing) {
                if (preferences[folderKey]) await openResult(result);
                renderDone(result);
            } else if (!result) {
                renderError(`${verb} 작업을 취소했습니다.`, true);
            }
        } catch (error) {
            renderError(String(error), running.signal.aborted);
        } finally {
            running = undefined;
        }
        if (closing) return requestClose();
        if (!result) return;
    }
    scheduleClose();
}

async function pollTasks() {
    const requests = await invoke<OpenRequest[]>('take_progress_tasks');
    for (const { paths, action } of requests) {
        if (!paths.length) continue;
        if (compress) queue.push({ sources: paths, options: action === 'compress-options' || preferences.showCompressOptions });
        else for (const path of paths) queue.push({ path, layout: action === 'extract-here' ? 'here' : 'named' });
    }
    updateQueueCount();
    if (queue.length) await processQueue();
}

document.addEventListener('click', event => {
    const control = (event.target as Element).closest<HTMLElement>('button');
    switch (control?.dataset.window || control?.dataset.action) {
        case 'minimize': void appWindow.minimize(); break;
        case 'close': void requestClose(); break;
        case 'cancel': void cancel(); break;
        case 'open': if (result) void openResult(result); break;
        case 'retry': if (active && !running) { queue.unshift(active); void processQueue(); } break;
    }
});

async function initialize() {
    await appWindow.onCloseRequested(event => { event.preventDefault(); void requestClose(); });
    await initializePreferences(previous => {
        if (preferences.textSize !== previous.textSize) void resize().catch(error => notify(String(error)));
        if (preferences[autoKey] !== previous[autoKey]) scheduleClose();
        if (result && !running && !previous[folderKey] && preferences[folderKey]) void openResult(result);
    }, notify);
    await listen<Progress>('progress', event => {
        if (executing && !running?.signal.aborted) updateProgress(event.payload);
    });
    await listen(`${appWindow.label}-queue`, () => void pollTasks().catch(error => notify(String(error))));
    await pollTasks();
}
renderRunning();
void initialize().catch(error => renderError(String(error)));
