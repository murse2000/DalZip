// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { PhysicalPosition } from '@tauri-apps/api/dpi';
import { archiveDrop } from '../src/archive-drop';

const paths = ['C:\\data\\archive.ZIP', 'C:\\data\\photos.tar.gz'];
const position = new PhysicalPosition(300, 900);
const enter = (files = paths) => archiveDrop({ type: 'enter', paths: files, position }, false);
const drop = (files = paths) => archiveDrop({ type: 'drop', paths: files, position }, false);
const target = () => document.getElementById('drop-extract')!;

beforeEach(() => {
    vi.stubGlobal('devicePixelRatio', 2);
    document.body.innerHTML = '<div id="drop-overlay"><p></p><div id="drop-extract" hidden></div></div>';
    target().getBoundingClientRect = () => new DOMRect(100, 400, 400, 100);
});
afterEach(() => vi.unstubAllGlobals());

test('고해상도 화면에서 별도 영역에 놓은 압축 파일들만 이름 폴더에 해제한다', () => {
    enter();
    expect(target().hidden).toBe(false);
    expect(target().classList.contains('active')).toBe(true);
    expect(drop()).toBe('extract-named');
    expect(target().hidden).toBe(true);
    expect(drop()).toBe('open');
});

test('일반 영역에 놓거나 다른 파일을 섞으면 기존 열기와 새 압축을 유지한다', () => {
    enter();
    const elsewhere = new PhysicalPosition(100, 100);
    archiveDrop({ type: 'over', position: elsewhere }, false);
    expect(target().classList.contains('active')).toBe(false);
    expect(archiveDrop({ type: 'drop', paths, position: elsewhere }, false)).toBe('open');
    enter([...paths, 'data.txt']);
    expect(target().hidden).toBe(true);
    expect(drop([...paths, 'data.txt'])).toBe('open');
    enter(['file.zip.002']);
    expect(target().hidden).toBe(true);
});

test('끌기를 취소하거나 다른 작업 중이면 빠른 해제를 시작하지 않는다', () => {
    enter();
    archiveDrop({ type: 'leave' }, false);
    expect(drop()).toBe('open');
    enter();
    expect(archiveDrop({ type: 'drop', paths, position }, true)).toBeUndefined();
    expect(document.querySelector('#drop-overlay.visible')).toBeNull();
});
