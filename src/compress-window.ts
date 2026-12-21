import './style.css';
import './extract.css';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { bytes, e, eta, name } from './format';

type Outcome = { warning: string | null; path: string; bytes: number; seconds: number; files: number; parts: number };
type Progress = { completed: number; total: number; elapsed: number; file: string };
type OpenRequest = { paths: string[]; action: string };
type Task = { sources: string[] };
type ViewState = 'idle' | 'running' | 'done' | 'error' | 'cancelled';

const appWindow = getCurrentWindow();
const root = document.querySelector<HTMLDivElement>('#app')!;
const queue: Task[] = [];
let active: Task | null = null;
let activeName = '';
let busy = false;
let viewState: ViewState = 'idle';
let progress: Progress | null = null;
let outcome: Outcome | null = null;
let errorMessage = '';
let cancelled = false;
let closeAfterCancel = false;
let folderOpened = false;
let lastSuccessPath: string | null = null;
let autoClose = false;
let openFolderOnDone = true;
let readyForTasks = false;
let saveChain: Promise<void> = Promise.resolve();
let autoCloseTimer: ReturnType<typeof setTimeout> | undefined;
let autoCloseTicker: ReturnType<typeof setInterval> | undefined;
let closeCountdown: number | null = null;

void appWindow.setTitle('DalZip 압축하기').catch(() => {});

const displayPath = (path: string) => path.replace(/^\\\\\?\\/, '');
function parentFolder(path: string) {
    const index = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
    if (index < 0) return path;
    const parent = path.slice(0, index);
    return parent.length === 2 && parent.endsWith(':') ? parent + path[index] : parent;
}
type CompressSettings = { autoClose: boolean; openFolder: boolean };
async function loadSettings() {
    try {
        const settings = await invoke<CompressSettings>('get_compress_settings');
        autoClose = settings.autoClose;
        openFolderOnDone = settings.openFolder;
    } catch {
        // 설정 파일을 읽지 못하면 기본값(자동 닫기 꺼짐, 폴더 열기 켜짐)을 사용합니다.
    }
}
function persistSettings() {
    const payload = { autoClose, openFolder: openFolderOnDone };
    saveChain = saveChain.catch(() => {}).then(async () => {
        try {
            await invoke('set_compress_settings', payload);
        } catch {
            // 설정 저장 실패는 다음 변경에서 다시 시도합니다.
        }
    });
}
function render() {
    if (viewState === 'running' || busy) {
        const pct = progress?.total ? Math.min(100, progress.completed / progress.total * 100) : 0;
        const speed = progress && progress.elapsed > 0 ? progress.completed / progress.elapsed : 0;
        const remaining = progress && progress.total > progress.completed && speed > 0
            ? (progress.total - progress.completed) / speed : null;
        const speedText = progress?.elapsed
            ? `${bytes(speed)}/s · ${progress.elapsed.toFixed(1)}초${remaining !== null ? ` · 남은 시간 ${eta(remaining)}` : ''}`
            : '';
        root.innerHTML = `<main class="extract-shell" aria-live="polite">
            <div class="ex-title-row"><span class="ex-spinner"></span><div><h1 title="${e(displayPath(activeName || '압축하기'))}">${e(displayPath(activeName || '압축하기'))}</h1><p>ZIP으로 압축하기</p></div><strong class="ex-percent">${pct.toFixed(0)}%</strong></div>
            <div class="ex-track"><span style="width:${pct}%"></span></div>
            <div class="ex-meta"><span class="ex-file" title="${e(progress?.file || '')}">${e(progress?.file || '준비 중…')}</span><span>${bytes(progress?.completed || 0)}${progress?.total ? ` / ${bytes(progress.total)}` : ''}</span></div>
            <div class="ex-meta muted"><span>${e(speedText)}</span><span>${queue.length ? `대기 ${queue.length}개` : ''}</span></div>
            <div class="ex-actions"><button type="button" class="ex-button" data-action="cancel" ${cancelled ? 'disabled' : ''}>${cancelled ? '취소 중…' : '취소'}</button></div>
        </main>`;
        return;
    }
    if (viewState === 'done' && outcome) {
        const hint = `${folderOpened ? '압축 파일이 있는 폴더를 열었습니다.' : '폴더 열기를 눌러 결과를 확인하세요.'}${closeCountdown !== null ? ` ${closeCountdown}초 후 자동으로 닫힙니다.` : ''}`;
        root.innerHTML = `<main class="extract-shell" aria-live="polite">
            <div class="ex-title-row"><span class="ex-badge ok">✓</span><div><h1>압축 완료</h1><p title="${e(activeName)}">${e(activeName)}</p></div></div>
            <p class="ex-summary">${outcome.files.toLocaleString()}개 항목 · ${bytes(outcome.bytes)} · ${outcome.seconds.toFixed(2)}초</p>
            <p class="ex-path" title="${e(displayPath(outcome.path))}">${e(displayPath(outcome.path))}</p>
            <p class="ex-hint">${e(hint)}</p>
            <div class="ex-options">
                <label class="ex-check"><input type="checkbox" id="auto-close" ${autoClose ? 'checked' : ''}> 자동으로 창 닫기 (3초 후)</label>
                <label class="ex-check"><input type="checkbox" id="open-folder" ${openFolderOnDone ? 'checked' : ''}> 폴더 열기</label>
            </div>
            <div class="ex-actions"><button type="button" class="ex-button primary" data-action="open">폴더 열기</button><button type="button" class="ex-button" data-action="close">닫기</button></div>
        </main>`;
        return;
    }
    if (viewState === 'error' || viewState === 'cancelled') {
        root.innerHTML = `<main class="extract-shell" aria-live="polite">
            <div class="ex-title-row"><span class="ex-badge error">!</span><div><h1>${viewState === 'cancelled' ? '압축 취소' : '압축 실패'}</h1><p title="${e(activeName)}">${e(activeName)}</p></div></div>
            <p class="ex-error">${e(errorMessage || '알 수 없는 오류가 발생했습니다.')}</p>
            <div class="ex-actions"><button type="button" class="ex-button primary" data-action="retry" ${!active ? 'disabled' : ''}>다시 시도</button><button type="button" class="ex-button" data-action="close">닫기</button></div>
        </main>`;
        return;
    }
    root.innerHTML = `<main class="extract-shell" aria-live="polite"><div class="ex-title-row"><span class="ex-spinner"></span><div><h1>압축 준비 중</h1><p>작업을 확인하고 있습니다…</p></div></div></main>`;
}

function clearAutoClose() {
    if (autoCloseTimer !== undefined) {
        clearTimeout(autoCloseTimer);
        autoCloseTimer = undefined;
    }
    if (autoCloseTicker !== undefined) {
        clearInterval(autoCloseTicker);
        autoCloseTicker = undefined;
    }
    closeCountdown = null;
}
function scheduleAutoClose() {
    clearAutoClose();
    if (!autoClose || viewState !== 'done' || busy || queue.length > 0) return;
    const deadline = Date.now() + 3000;
    closeCountdown = 3;
    render();
    autoCloseTicker = setInterval(() => {
        if (viewState !== 'done' || !autoClose || busy) {
            clearAutoClose();
            render();
            return;
        }
        const remaining = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
        if (remaining !== closeCountdown) {
            closeCountdown = remaining;
            render();
        }
    }, 200);
    autoCloseTimer = setTimeout(() => {
        clearAutoClose();
        if (viewState === 'done' && autoClose && !busy) {
            void closeWindow();
        } else {
            render();
        }
    }, 3000);
}
async function openResultFolder(filePath: string) {
    try {
        await invoke('open_folder', { path: parentFolder(filePath) });
        return true;
    } catch {
        return false;
    }
}
async function closeWindow() {
    clearAutoClose();
    await saveChain.catch(() => {});
    try {
        await invoke('close_compress_window');
    } catch {
        await appWindow.close().catch(() => {});
    }
}
async function requestClose() {
    if (busy) {
        closeAfterCancel = true;
        cancelled = true;
        try {
            await invoke('cancel_job');
        } catch {
            // ignore
        }
        render();
        return;
    }
    await closeWindow();
}
async function runTask(item: Task) {
    clearAutoClose();
    active = item;
    activeName = name(item.sources[0] || '압축하기');
    busy = true;
    cancelled = false;
    closeAfterCancel = false;
    progress = null;
    outcome = null;
    errorMessage = '';
    folderOpened = false;
    viewState = 'running';
    void appWindow.setTitle(`압축하기 - ${activeName}`).catch(() => {});
    render();
    try {
        const output = await invoke<string>('suggest_unique_output', { sources: item.sources, format: 'zip' });
        if (cancelled || closeAfterCancel) {
            busy = false;
            progress = null;
            errorMessage = '압축을 취소했습니다.';
            viewState = 'cancelled';
            render();
            if (closeAfterCancel) await closeWindow();
            return;
        }
        activeName = name(output);
        void appWindow.setTitle(`압축하기 - ${activeName}`).catch(() => {});
        render();
        const result = await invoke<Outcome>('create_archive', {
            args: {
                sources: item.sources,
                output,
                level: 6,
                format: 'zip',
                trashAfter: false,
                password: null,
                zipCrypto: false,
                zipZstd: false,
                encryptHeader: false,
                splitSize: null,
            },
        });
        clearAutoClose();
        outcome = result;
        activeName = name(result.path);
        busy = false;
        progress = null;
        errorMessage = '';
        viewState = 'done';
        if (queue.length) {
            lastSuccessPath = result.path;
            render();
        } else {
            lastSuccessPath = null;
            folderOpened = openFolderOnDone ? await openResultFolder(result.path) : false;
            render();
            scheduleAutoClose();
        }
    } catch (caught) {
        busy = false;
        progress = null;
        if (cancelled || closeAfterCancel) {
            errorMessage = '압축을 취소했습니다.';
            viewState = 'cancelled';
            render();
            if (closeAfterCancel) await closeWindow();
            return;
        }
        errorMessage = String(caught);
        viewState = 'error';
        render();
    }
}
async function processQueue() {
    if (busy || closeAfterCancel) return;
    const item = queue.shift();
    if (!item) {
        if (lastSuccessPath && openFolderOnDone) {
            const target = lastSuccessPath;
            lastSuccessPath = null;
            await openResultFolder(target);
        }
        return;
    }
    await runTask(item);
    if (viewState === 'done' && queue.length && !busy) void processQueue();
}
async function pollTasks() {
    try {
        const requests = await invoke<OpenRequest[]>('take_compress_tasks');
        for (const request of requests) {
            if (request.paths.length) queue.push({ sources: request.paths });
        }
    } catch (caught) {
        errorMessage = String(caught);
        viewState = 'error';
        render();
        return;
    }
    if (queue.length && !busy) void processQueue();
}
async function cancelTask() {
    if (!busy || cancelled) return;
    cancelled = true;
    render();
    try {
        await invoke('cancel_job');
    } catch {
        // 이미 작업이 끝난 경우 무시합니다.
    }
}
async function retryTask() {
    if (!active || busy) return;
    await runTask(active);
    if (viewState === 'done' && queue.length && !busy) void processQueue();
}

for (const control of document.querySelectorAll<HTMLElement>('[data-window]')) {
    control.addEventListener('click', () => {
        const action = control.dataset.window;
        if (action === 'minimize') void appWindow.minimize().catch(() => {});
        else if (action === 'close') void requestClose();
    });
}
root.addEventListener('click', event => {
    const target = (event.target as HTMLElement).closest<HTMLElement>('[data-action]');
    if (!target) return;
    const action = target.dataset.action;
    if (action === 'cancel') void cancelTask();
    else if (action === 'open' && outcome) void openResultFolder(outcome.path).then(opened => { folderOpened = opened; render(); });
    else if (action === 'close') void closeWindow();
    else if (action === 'retry') void retryTask();
});
root.addEventListener('change', event => {
    const target = event.target as HTMLInputElement;
    if (target.id === 'auto-close') {
        autoClose = target.checked;
        persistSettings();
        if (autoClose && viewState === 'done' && !busy && queue.length === 0) {
            scheduleAutoClose();
            render();
        } else {
            clearAutoClose();
            render();
        }
    } else if (target.id === 'open-folder') {
        openFolderOnDone = target.checked;
        persistSettings();
        if (openFolderOnDone && viewState === 'done' && outcome && !busy) {
            void openResultFolder(outcome.path).then(opened => {
                folderOpened = opened;
                if (opened) lastSuccessPath = null;
                render();
            });
        } else {
            render();
        }
    }
});
void listen<Progress>('progress', event => {
    if (!busy || !active) return;
    progress = event.payload;
    render();
});
void listen('compress-queue', () => {
    if (readyForTasks) void pollTasks();
});
void appWindow.onCloseRequested(async event => {
    event.preventDefault();
    await requestClose();
});
render();
void (async () => {
    await loadSettings();
    readyForTasks = true;
    render();
    await pollTasks();
})();
