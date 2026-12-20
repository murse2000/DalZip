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
