export type Entry = { name: string; size: number; compressed: number; directory: boolean; encrypted: boolean };
export const columns = [
    ['name', '이름 / 경로'],
    ['size', '원본 크기'],
    ['compressed', '압축 크기'],
    ['ratio', '압축률'],
] as const;
export type SortKey = typeof columns[number][0];
const names = new Intl.Collator('ko-KR', { numeric: true, sensitivity: 'base' });

// TAR와 일부 솔리드 압축은 항목별 압축 크기를 제공하지 않습니다.
export function compressionRatio(entry: Entry) {
    return entry.directory || !entry.size || !entry.compressed
        ? null : 100 * (1 - entry.compressed / entry.size);
}

function metric(entry: Entry, key: Exclude<SortKey, 'name'>) {
    if (key === 'ratio') return compressionRatio(entry);
    return key === 'compressed' ? entry.compressed || null : entry.size;
}

// Rust의 선택 해제 API가 사용하는 원래 번호를 유지하고 표시 순서만 정렬합니다.
export class ArchiveList {
    private readonly order: number[];
    key: SortKey = 'name';
    descending = false;

    constructor(private readonly entries: readonly Entry[]) {
        this.order = entries.map((_, index) => index);
        this.sort();
    }

    sortBy(key: SortKey) {
        this.descending = this.key === key && !this.descending;
        this.key = key;
        this.sort();
    }

    private sort() {
        const { key, entries } = this;
        const direction = this.descending ? -1 : 1;
        this.order.sort((i, j) => {
            const a = entries[i], b = entries[j];
            if (a.directory !== b.directory) return a.directory ? -1 : 1;
            if (key !== 'name' && !a.directory) {
                const left = metric(a, key), right = metric(b, key);
                if (left !== right) {
                    if (left === null) return 1;
                    if (right === null) return -1;
                    return direction * (left - right);
                }
            }
            return (key === 'name' ? direction : 1) * names.compare(a.name, b.name) || i - j;
        });
    }

    matching(query: string): readonly number[] {
        const needle = query.toLocaleLowerCase();
        return needle ? this.order.filter(i => this.entries[i].name.toLocaleLowerCase().includes(needle)) : this.order;
    }
}
