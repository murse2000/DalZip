// @vitest-environment jsdom
/// <reference types="vite/client" />
import { afterEach, expect, test, vi } from 'vitest';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { emit } from '@tauri-apps/api/event';
import markup from '../progress.html?raw';
import type { Preferences } from '../src/preferences';

const get = (selector: string) => document.querySelector<HTMLInputElement>(selector)!;
const flush = () => vi.advanceTimersByTimeAsync(0);
const create = vi.fn(), extract = vi.fn(), openFolder = vi.fn(), close = vi.fn(), cancel = vi.fn();
const sources = ['/data/a.txt', '/data/b.txt'];
const outcome = { path: '/data/a (2).zip', files: 2, bytes: 2048 };

async function launch(action: string, paths: string[], prefs: Partial<Preferences> = {}) {
    vi.useFakeTimers();
    // Each webview owns its document and document-level listeners.
    const page = document.implementation.createHTMLDocument();
    page.documentElement.innerHTML = markup;
    vi.stubGlobal('document', page);
    vi.stubGlobal('isTauri', true);
    mockWindows(action.startsWith('compress') ? 'compress' : 'extract');
    const tasks = [{ action, paths }];
    const { preferences } = await import('../src/preferences');
    const settings = { ...preferences, ...prefs };
    mockIPC((cmd, args) => {
        switch (cmd) {
            case 'get_preferences': return settings;
            case 'set_preference': {
                const { key, value } = args as { key: string; value: boolean };
                Object.assign(settings, { [key]: value });
                return emit('preferences-changed', settings);
            }
            case 'take_progress_tasks': return tasks.splice(0);
            case 'suggest_unique_output': return outcome.path;
            case 'create_archive': return create(args);
            case 'extract_archive': return extract(args);
            case 'cancel_job': return cancel();
            case 'open_folder': return openFolder(args);
            case 'close_progress_window': return close();
        }
    }, { shouldMockEvents: true });
    await import('../src/progress-window');
    await flush();
    return settings;
}

afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.resetModules();
    vi.resetAllMocks();
    clearMocks();
    localStorage.clear();
});

test('빠른 ZIP은 선택 항목을 묶고, 완료 설정 변경을 반영한 뒤 3초 후 닫힌다', async () => {
    create.mockResolvedValueOnce(outcome);
    const settings = await launch('compress', sources);
    expect(create).toHaveBeenCalledExactlyOnceWith({
        args: { sources, output: outcome.path, format: 'zip', level: 6, password: null, trashAfter: false },
    });
    expect(get('h1').textContent).toBe('압축 완료');
    expect(get('.ex-path').textContent).toBe(outcome.path);
    expect(openFolder).toHaveBeenCalledExactlyOnceWith({ path: '/data' });
    get('#auto-close').click();
    await flush();
    expect(settings.compressAutoClose).toBe(true);
    expect(settings.extractAutoClose).toBe(false);
    await vi.advanceTimersByTimeAsync(2999);
    expect(get('#seconds').textContent).toBe('1');
    expect(close).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(close).toHaveBeenCalledOnce();
});

test('압축 옵션 취소 시 쓰지 않으며 재시도는 빈 암호로 새로 시작한다', async () => {
    create.mockResolvedValueOnce(outcome);
    await launch('compress-options', sources, { compressOpenFolder: false });
    get('#quick-password').value = 'temporary';
    get('#quick-cancel').click();
    await flush();
    expect(create).not.toHaveBeenCalled();
    expect(get('h1').textContent).toBe('압축 취소');
    get('[data-action=retry]').click();
    await flush();
    expect(get('#quick-password').value).toBe('');
    get('#quick-password').value = get('#quick-confirm').value = '달집';
    get('#quick-level').value = '9';
    get('#quick-start').click();
    await flush();
    expect(create).toHaveBeenCalledExactlyOnceWith({
        args: { sources, output: outcome.path, format: 'zip', level: 9, password: '달집', trashAfter: false },
    });
    expect(openFolder).not.toHaveBeenCalled();
    expect(get('h1').textContent).toBe('압축 완료');
});

test('진행률 갱신 중에도 취소 버튼이 유지되고 취소 요청은 한 번만 보낸다', async () => {
    create.mockImplementationOnce(() => new Promise((_, reject) => {
        cancel.mockImplementationOnce(() => reject('작업을 취소했습니다.'));
    }));
    await launch('compress', sources, { compressAutoClose: true });
    const button = get('[data-action=cancel]');
    await emit('progress', { completed: 1024, total: 2048, elapsed: 1, file: '<file>' });
    expect(get('[role=progressbar]').getAttribute('aria-valuenow')).toBe('50');
    expect(get('#ex-size').textContent).toBe('1 KB / 2 KB');
    expect(get('#ex-file').textContent).toBe('<file>');
    expect(get('[data-action=cancel]')).toBe(button);
    button.click();
    button.click();
    await vi.advanceTimersByTimeAsync(4000);
    expect(cancel).toHaveBeenCalledOnce();
    expect(get('h1').textContent).toBe('압축 취소');
    expect(close).not.toHaveBeenCalled();
    expect(openFolder).not.toHaveBeenCalled();
});

test('암호 오류 후 다시 입력해 해제하고 파일 수, 크기와 결과 폴더를 표시한다', async () => {
    // jsdom has no native dialog methods. Keep the actual password form and submit handler.
    HTMLDialogElement.prototype.showModal = function () { this.open = true; };
    HTMLDialogElement.prototype.close = function (value = '') {
        this.open = false;
        this.returnValue = value;
        this.dispatchEvent(new Event('close'));
    };
    const path = '/data/locked.zip';
    localStorage.setItem('dalzip-limit', '32');
    extract.mockRejectedValueOnce('PASSWORD_REQUIRED').mockRejectedValueOnce('PASSWORD_INCORRECT')
        .mockResolvedValueOnce({ ...outcome, path: '/data/locked' });
    await launch('extract-named', [path]);
    for (const password of ['오답', '정답']) {
        get('dialog input').value = password;
        get('dialog form').dispatchEvent(new Event('submit', { cancelable: true }));
        await flush();
        if (password === '오답') expect(get('dialog h2').textContent).toContain('올바르지 않습니다');
    }
    expect(extract.mock.calls).toEqual([null, '오답', '정답'].map(password =>
        [{ path, layout: 'named', password, limitGib: 32 }]));
    expect(get('h1').textContent).toBe('압축 풀기 완료');
    expect(get('.extract-shell p').textContent).toBe('2개 파일 · 2 KB');
    expect(openFolder).toHaveBeenCalledExactlyOnceWith({ path: '/data/locked' });
    expect(document.querySelector('dialog')).toBeNull();
});
