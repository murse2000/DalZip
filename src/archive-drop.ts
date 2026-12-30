import type { DragDropEvent } from '@tauri-apps/api/webview';

export const extensions = ['zip','zipx','7z','rar','tar','gz','tgz','bz2','tbz2','xz','txz','zst'];
export const archiveFilters = [...extensions, '001'];
const extractable = (path: string) => archiveFilters.includes(path.split('.').pop()!.toLowerCase());
export const archiveLike = (path: string) => extractable(path) || /\.\d{3}$/i.test(path);

// Tauri 전송 좌표는 물리 픽셀, DOM 경계는 CSS 픽셀입니다.
export function archiveDrop(event: DragDropEvent, blocked: boolean) {
    const overlay = document.getElementById('drop-overlay')!;
    const target = document.getElementById('drop-extract')!;
    if (!blocked && event.type === 'enter') {
        overlay.classList.add('visible');
        target.hidden = !event.paths.length || !event.paths.every(extractable);
        overlay.querySelector('p')!.textContent = event.paths.length === 1 && archiveLike(event.paths[0])
            ? '압축 파일을 엽니다.' : '새 압축에 추가합니다.';
    }
    let quick = false;
    if (!blocked && event.type !== 'leave' && !target.hidden && overlay.classList.contains('visible')) {
        const rect = target.getBoundingClientRect();
        const x = event.position.x / window.devicePixelRatio;
        const y = event.position.y / window.devicePixelRatio;
        quick = x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom;
        target.classList.toggle('active', quick);
    }
    if (blocked || event.type === 'drop' || event.type === 'leave') {
        overlay.classList.remove('visible');
        target.hidden = true;
        target.classList.remove('active');
    }
    if (event.type === 'drop' && !blocked) {
        return quick && event.paths.every(extractable) ? 'extract-named' : 'open';
    }
}
