import { expect, test } from 'vitest';
import { ArchiveList, compressionRatio, type Entry } from '../src/archive-list';

const file = (name: string, size: number, compressed: number): Entry =>
    ({ name, size, compressed, directory: false, encrypted: false });
const entries = [
    file('docs/10.txt', 80, 40),
    file('docs/2.TXT', 100, 70),
    { ...file('docs/', 0, 0), directory: true },
    file('doc.pdf', 50, 0),
    file('empty', 0, 2),
];

test('숫자를 포함한 경로를 정렬하고 내림차순에서도 폴더를 앞에 둔다', () => {
    const list = new ArchiveList(entries);
    expect(list.matching('')).toEqual([2, 3, 1, 0, 4]);
    list.sortBy('name');
    expect(list.matching('')).toEqual([2, 4, 0, 1, 3]);
    expect(list.matching('.txt')).toEqual([0, 1]);
    list.sortBy('size');
    expect(list.matching('')).toEqual([2, 4, 3, 0, 1]);
    list.sortBy('size');
    expect(list.matching('')).toEqual([2, 1, 0, 3, 4]);
});

test('압축 크기와 절약률은 알 수 없는 값을 마지막에 두고 0바이트를 구분한다', () => {
    const list = new ArchiveList(entries);
    list.sortBy('compressed');
    expect(list.matching('')).toEqual([2, 4, 0, 1, 3]);
    list.sortBy('ratio');
    expect(list.matching('')).toEqual([2, 1, 0, 3, 4]);
    list.sortBy('ratio');
    expect(list.matching('')).toEqual([2, 0, 1, 3, 4]);
    expect(compressionRatio(entries[4])).toBeNull();
    expect(compressionRatio(file('stored', 10, 10))).toBe(0);
    expect(compressionRatio(file('larger', 10, 12))).toBeCloseTo(-20);
});

test('검색, 페이지 이동과 정렬을 거쳐도 선택한 원본 번호가 바뀌지 않는다', () => {
    const input = Array.from({ length: 320 }, (_, i) => file('a/' + (320 - i), i, 20));
    const list = new ArchiveList(input);
    const page = list.matching('A/').slice(150, 300);
    const index = page[0];
    expect(index).toBe(169);
    list.sortBy('size');
    expect(list.matching('151')).toEqual([index]);
    expect(input[index].name).toBe('a/151');
});
