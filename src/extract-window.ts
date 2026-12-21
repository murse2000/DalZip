import './style.css';
import './extract.css';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { bytes, e, eta, name } from './format';
import { requestPassword } from './dialogs';

type Outcome = { warning: string | null; path: string; bytes: number; seconds: number; files: number; parts: number };
type Progress = { completed: number; total: number; elapsed: number; file: string };
type OpenRequest = { paths: string[]; action: string };
type Task = { path: string; layout: 'here' | 'named' };
type ViewState = 'idle' | 'running' | 'done' | 'error' | 'cancelled';

const appWindow = getCurrentWindow();
const root = document.querySelector<HTMLDivElement>('#app')!;
const queue: Task[] = [];
let active: Task | null = null;
let busy = false;
let viewState: ViewState = 'idle';
let progress: Progress | null = null;
let outcome: Outcome | null = null;
let errorMessage = '';
let taskPassword: string | null = null;
let cancelled = false;
let closeAfterCancel = false;
let folderOpened = false;
let lastSuccessPath: string | null = null;
let limit = Number(localStorage.getItem('dalzip-limit') || 20);
if (!Number.isInteger(limit) || limit < 1 || limit > 2048) limit = 20;

void appWindow.setTitle('DalZip 압축 풀기').catch(() => {});

const displayPath = (path: string) => path.replace(/^\\\\\?\\/, '');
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
            <div class="ex-title-row"><span class="ex-spinner"></span><div><h1 title="${e(name(active?.path || ''))}">${e(name(active?.path || '압축 풀기'))}</h1><p>${active?.layout === 'named' ? '새 폴더에 압축 풀기' : '현재 폴더에 압축 풀기'}</p></div><strong class="ex-percent">${pct.toFixed(0)}%</strong></div>
            <div class="ex-track"><span style="width:${pct}%"></span></div>
            <div class="ex-meta"><span class="ex-file" title="${e(progress?.file || '')}">${e(progress?.file || '준비 중…')}</span><span>${bytes(progress?.completed || 0)}${progress?.total ? ` / ${bytes(progress.total)}` : ''}</span></div>
            <div class="ex-meta muted"><span>${e(speedText)}</span><span>${queue.length ? `대기 ${queue.length}개` : ''}</span></div>
            <div class="ex-actions"><button type="button" class="ex-button" data-action="cancel" ${cancelled ? 'disabled' : ''}>${cancelled ? '취소 중…' : '취소'}</button></div>
        </main>`;
        return;
    }
    if (viewState === 'done' && outcome) {
        root.innerHTML = `<main class="extract-shell" aria-live="polite">
            <div class="ex-title-row"><span class="ex-badge ok">✓</span><div><h1>압축 풀기 완료</h1><p title="${e(name(active?.path || ''))}">${e(name(active?.path || ''))}</p></div></div>
            <p class="ex-summary">${outcome.files.toLocaleString()}개 파일 · ${bytes(outcome.bytes)} · ${outcome.seconds.toFixed(2)}초</p>
            <p class="ex-path" title="${e(displayPath(outcome.path))}">${e(displayPath(outcome.path))}</p>
            <p class="ex-hint">${folderOpened ? '압축을 푼 폴더를 열었습니다. 폴더를 다시 열거나 창을 닫을 수 있습니다.' : '압축을 풀었습니다. 폴더 열기를 눌러 결과를 확인하세요.'}</p>
            <div class="ex-actions"><button type="button" class="ex-button primary" data-action="open">폴더 열기</button><button type="button" class="ex-button" data-action="close">닫기</button></div>
        </main>`;
        return;
    }
    if (viewState === 'error' || viewState === 'cancelled') {
        root.innerHTML = `<main class="extract-shell" aria-live="polite">
            <div class="ex-title-row"><span class="ex-badge error">!</span><div><h1>${viewState === 'cancelled' ? '압축 풀기 취소' : '압축 풀기 실패'}</h1><p title="${e(name(active?.path || ''))}">${e(name(active?.path || ''))}</p></div></div>
            <p class="ex-error">${e(errorMessage || '알 수 없는 오류가 발생했습니다.')}</p>
            <div class="ex-actions"><button type="button" class="ex-button primary" data-action="retry" ${!active ? 'disabled' : ''}>다시 시도</button><button type="button" class="ex-button" data-action="close">닫기</button></div>
        </main>`;
        return;
    }
    root.innerHTML = `<main class="extract-shell" aria-live="polite"><div class="ex-title-row"><span class="ex-spinner"></span><div><h1>압축 풀기 준비 중</h1><p>작업을 확인하고 있습니다…</p></div></div></main>`;
}

async function openFolder(path: string) {
    try {
        await invoke('open_folder', { path });
        return true;
    } catch {
        return false;
    }
}
async function closeWindow() {
    try {
        await invoke('close_extract_window');
    } catch {
        await appWindow.close().catch(() => {});
    }
}
async function runTask(item: Task) {
    active = item;
    busy = true;
    cancelled = false;
    closeAfterCancel = false;
    progress = null;
    outcome = null;
    errorMessage = '';
    taskPassword = null;
    folderOpened = false;
    viewState = 'running';
    void appWindow.setTitle(`압축 풀기 - ${name(item.path)}`).catch(() => {});
    render();
    for (;;) {
        try {
            const result = await invoke<Outcome>('extract_archive', {
                path: item.path,
                password: taskPassword,
                limitGib: limit,
                layout: item.layout,
            });
            outcome = result;
            busy = false;
            progress = null;
            errorMessage = '';
            viewState = 'done';
            if (queue.length) lastSuccessPath = result.path;
            render();
            if (!queue.length) {
                folderOpened = await openFolder(result.path);
                if (folderOpened) lastSuccessPath = null;
                render();
            }
            return;
        } catch (caught) {
            const message = String(caught);
            if (message.includes('PASSWORD_REQUIRED') || message.includes('PASSWORD_INCORRECT')) {
                const value = await requestPassword(message.includes('PASSWORD_INCORRECT'));
                if (value === null) {
                    busy = false;
                    progress = null;
                    cancelled = true;
                    errorMessage = '암호 입력을 취소했습니다.';
                    viewState = 'cancelled';
                    render();
                    if (closeAfterCancel) await closeWindow();
                    return;
                }
                taskPassword = value;
                busy = true;
                viewState = 'running';
                render();
                continue;
            }
            busy = false;
            progress = null;
            if (cancelled || closeAfterCancel) {
                errorMessage = '압축 풀기를 취소했습니다.';
                viewState = 'cancelled';
                render();
                if (closeAfterCancel) {
                    await closeWindow();
                    return;
                }
                return;
            }
            errorMessage = message;
            viewState = 'error';
            render();
            return;
        }
    }
}
async function processQueue() {
    if (busy || closeAfterCancel) return;
    const item = queue.shift();
    if (!item) {
        if (lastSuccessPath) {
            const target = lastSuccessPath;
            lastSuccessPath = null;
            await openFolder(target);
        }
        return;
    }
    await runTask(item);
    if (viewState === 'done' && queue.length && !busy) void processQueue();
}
async function pollTasks() {
    try {
        const requests = await invoke<OpenRequest[]>('take_extract_tasks');
        for (const request of requests) {
            const layout = request.action === 'extract-here' ? 'here' : 'named';
            for (const path of request.paths) queue.push({ path, layout });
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
    if (viewState === 'cancelled') {
        // 취소 플래그는 새 작업 시작 시 초기화됩니다.
    }
    await runTask(active);
    if (viewState === 'done' && queue.length && !busy) void processQueue();
}

root.addEventListener('click', event => {
    const target = (event.target as HTMLElement).closest<HTMLElement>('[data-action]');
    if (!target) return;
    const action = target.dataset.action;
    if (action === 'cancel') void cancelTask();
    else if (action === 'open' && outcome) void openFolder(outcome.path).then(opened => { folderOpened = opened; render(); });
    else if (action === 'close') void closeWindow();
    else if (action === 'retry') void retryTask();
});
void listen<Progress>('progress', event => {
    if (!busy || !active) return;
    progress = event.payload;
    render();
});
void listen('extract-queue', () => { void pollTasks(); });
void appWindow.onCloseRequested(async event => {
    event.preventDefault();
    if (busy) {
        closeAfterCancel = true;
        cancelled = true;
        try {
            await invoke('cancel_job');
        } catch {
            // ignore
        }
        document.querySelector<HTMLDialogElement>('dialog[open]')?.close('cancel');
        render();
        return;
    }
    await closeWindow();
});
render();
void pollTasks();
