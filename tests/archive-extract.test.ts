// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { emit, TauriEvent } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';

const get = (selector: string) => document.querySelector<HTMLElement>(selector)!;
const path = '/data/source.zip';
const picker = vi.fn();
const extract = vi.fn();

afterEach(() => {
    clearMocks();
    vi.resetAllMocks();
    vi.resetModules();
    vi.unstubAllGlobals();
    localStorage.clear();
    document.body.replaceChildren();
});

beforeEach(async () => {
    document.body.innerHTML = '<div id="app"></div>';
    vi.stubGlobal('isTauri', true);
    mockWindows('main');
    const entries = ['b.txt', 'a.txt'].map((name, i) => ({
        name, size: i + 1, compressed: 1, directory: false, encrypted: false,
    }));
    mockIPC((cmd, payload) => {
        switch (cmd) {
            case 'get_preferences': return { mainOpenFolder: false };
            case 'pending_files': return [{ action: 'open', paths: [path] }];
            case 'inspect_archive': return { path, entries, sizeKnown: true, totalSize: 3, archiveSize: 2, format: 'ZIP' };
            case 'plugin:dialog|open': return picker(payload && 'options' in payload && payload.options);
            case 'extract_archive': return extract(payload);
        }
    }, { shouldMockEvents: true });
    await import('../src/main');
    await vi.waitFor(() => expect(get('.file-row b')?.textContent).toBe('a.txt'));
});

test('정렬한 행은 원래 번호로 해제하고 성공한 상위 폴더만 다시 제안한다', async () => {
    picker.mockReturnValueOnce('/out').mockReturnValueOnce('/error').mockReturnValue(null);
    extract.mockResolvedValueOnce({ path: '/out/source', bytes: 2, files: 1 })
        .mockRejectedValueOnce('해제 실패');
    get('.row-check').click();
    get('[data-sort="size"]').click();
    expect(get('.file-row b').textContent).toBe('b.txt');
    expect(get('.row-check:checked').dataset.select).toBe('1');
    get('#extract-selected').click();
    await vi.waitFor(() => expect(get('#extract-selected').hidden).toBe(true));
    expect(extract).toHaveBeenCalledWith(expect.objectContaining({ path, selection: [1], destination: '/out' }));
    get('#extract').click();
    await vi.waitFor(() => expect(get('#toast').textContent).toContain('해제 실패'));
    get('#extract').click();
    expect(picker.mock.calls.map(([opts]) => opts.defaultPath)).toEqual([undefined, '/out', '/out']);
    expect(extract).toHaveBeenCalledTimes(2);
    get('[data-page="home"]').click();
    get('#clear-recent').click();
    expect(localStorage.getItem('dalzip-last-extract-folder')).toBeNull();
});

test('해제 영역에 놓으면 폴더 선택 없이 named 작업을 시작하고 취소 시 나머지 파일을 건너뛴다', async () => {
    extract.mockRejectedValueOnce('작업을 취소했습니다.');
    const drag = { paths: [path, '/data/next.7z'], position: { x: 80, y: 110 } };
    get('#drop-extract').getBoundingClientRect = () => new DOMRect(20, 80, 120, 60);
    await emit(TauriEvent.DRAG_ENTER, drag);
    expect(get('#drop-extract').hidden).toBe(false);
    await emit(TauriEvent.DRAG_DROP, drag);
    await vi.waitFor(() => expect(get('.job-heading')?.textContent).toContain('작업을 취소했습니다'));
    expect(get('.job-batch').textContent).toContain('취소 2개');
    expect(picker).not.toHaveBeenCalled();
    expect(extract).toHaveBeenCalledTimes(1);
    expect(extract).toHaveBeenCalledWith(expect.objectContaining({ path, layout: 'named', limitGib: 20 }));
    expect(localStorage.getItem('dalzip-last-extract-folder')).toBeNull();
});
