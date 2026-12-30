// @vitest-environment jsdom
import { afterEach, expect, test, vi } from 'vitest';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { displayPath, outputForFormat, parentFolder } from '../src/compression';
import { chooseCompression } from '../src/quick-options';

afterEach(() => {
    clearMocks();
    document.body.replaceChildren();
});

const get = (id: string) => document.getElementById('quick-' + id) as HTMLInputElement;
const select = async (format: string) => {
    get('format').value = format;
    get('format').dispatchEvent(new Event('change'));
    await vi.waitFor(() => expect(get('start').disabled).toBe(false));
};

test('기본 저장 위치와 탐색기 경로에서 드라이브 루트와 네트워크 공유 이름을 보존한다', () => {
    expect(parentFolder('/backup.zip')).toBe('/');
    expect(parentFolder('C:\\backup.zip')).toBe('C:\\');
    expect(displayPath('\\\\?\\UNC\\server\\dir\\a.7z')).toBe('\\\\server\\dir\\a.7z');
    expect(displayPath('\\\\?\\D:\\a.zip')).toBe('D:\\a.zip');
    expect(outputForFormat('D:\\문서.2.TAR.GZ', '7z')).toBe('D:\\문서.2.7z');
});

test('저장 위치를 고른 뒤 형식 변경 시 경로와 압축 수준을 보존하고 암호가 틀리면 보류한다', async () => {
    const picker = vi.fn(() => 'D:\\내 문서\\새 이름.zip');
    mockIPC(cmd => { if (cmd === 'plugin:dialog|save') return picker(); });
    const result = chooseCompression(document.body, ['a.txt', 'b.txt'], 'C:\\a.zip', new AbortController().signal);
    get('browse').click();
    await vi.waitFor(() => expect(picker).toHaveBeenCalledOnce());
    await vi.waitFor(() => expect(get('output').value).toBe('D:\\내 문서\\새 이름.zip'));
    get('level').value = '9';
    await select('7z');
    get('password').value = '달집';
    get('start').click();
    expect(get('error').textContent).toContain('일치하지');
    get('confirm').value = '달집';
    get('start').click();
    await expect(result).resolves.toEqual({ format: '7z', level: 9, output: 'D:\\내 문서\\새 이름.7z', password: '달집' });
    expect(get('password').value + get('confirm').value).toBe('');
});

test('암호 없는 형식으로 바꾸면 입력한 암호를 지우고 저장 대화상자의 복합 확장자를 복원한다', async () => {
    mockIPC(cmd => cmd === 'plugin:dialog|save' ? 'D:\\backup.gz' : 'C:\\a (2).tar.gz');
    const result = chooseCompression(document.body, ['a.txt'], 'C:\\a.zip', new AbortController().signal);
    get('password').value = get('confirm').value = 'test';
    await select('tar.gz');
    expect(get('output').value).toBe('C:\\a (2).tar.gz');
    expect(get('protection').hidden).toBe(true);
    get('browse').click();
    await vi.waitFor(() => expect(get('output').value).toBe('D:\\backup.tar.gz'));
    get('start').click();
    await expect(result).resolves.toEqual({ output: 'D:\\backup.tar.gz', format: 'tar.gz', level: 6, password: null });
});

test('옵션 창을 닫으면 작업을 시작하지 않고 암호를 지운다', async () => {
    const job = new AbortController();
    const result = chooseCompression(document.body, ['a.txt'], 'C:\\a.zip', job.signal);
    get('password').value = 'temp';
    job.abort();
    await expect(result).resolves.toBeNull();
    expect(get('password').value).toBe('');
});
