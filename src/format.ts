// 화면과 파일 이름 처리에 공통으로 쓰는 순수 함수입니다.
export const e = (s: string) => s.replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]!));
export const name = (p: string) => p.split(/[\\/]/).pop() || p;
export const stem = (fileName: string) => {
    const lower = fileName.toLowerCase();
    for (const suffix of ['.tar.gz', '.tar.bz2', '.tar.xz', '.tar.zst']) if (lower.endsWith(suffix) && fileName.length > suffix.length) return fileName.slice(0, -suffix.length);
    const dot = fileName.lastIndexOf('.');
    return dot > 0 ? fileName.slice(0, dot) : fileName;
};
export const bytes = (n: number) => {
    if (!n) return '0 B';
    const i = Math.min(Math.floor(Math.log(n) / Math.log(1024)), 4);
    return `${(n / 1024 ** i).toLocaleString('ko-KR', { maximumFractionDigits: i ? 1 : 0 })} ${['B', 'KB', 'MB', 'GB', 'TB'][i]}`;
};
export const eta = (seconds: number | null | undefined) => {
    if (seconds == null || !Number.isFinite(seconds) || seconds < 0) return '';
    if (seconds < 1) return '1초 미만';
    const total = Math.ceil(seconds);
    if (total < 60) return `${total}초`;
    const minutes = Math.floor(total / 60);
    const rest = total % 60;
    if (minutes < 60) return rest ? `${minutes}분 ${rest}초` : `${minutes}분`;
    const hours = Math.floor(minutes / 60);
    const mins = minutes % 60;
    return mins ? `${hours}시간 ${mins}분` : `${hours}시간`;
};
