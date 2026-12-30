export const createFormats = ['zip', '7z', 'tar.gz', 'tar.zst', 'tar.xz', 'tar.bz2'];
export type Compression = { format: string; level: number; output: string; password: string | null };

export const supportsPassword = (format: string) => format === 'zip' || format === '7z';

export function displayPath(path: string) {
    return path.replace(/^\\\\\?\\UNC\\/i, '\\\\').replace(/^\\\\\?\\/, '');
}

export function parentFolder(path: string) {
    const index = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
    if (index < 0) return path;
    if (index === 0 || path[index - 1] === ':') return path.slice(0, index + 1);
    return path.slice(0, index);
}

export function outputForFormat(path: string, format: string) {
    const suffix = createFormats.find(ext => path.toLowerCase().endsWith('.' + ext));
    if (suffix === format) return path;
    const base = suffix ? path.slice(0, -suffix.length - 1) : path;
    return `${base}.${format}`;
}
