import { expect, test } from 'vitest';
import { bytes, e, name, stem } from '../src/format';

test('HTML 특수 문자를 이스케이프한다', () => {
    expect(e(`<b>"a" & 'b'</b>`)).toBe('&lt;b&gt;&quot;a&quot; &amp; &#39;b&#39;&lt;/b&gt;');
});

test('파일 이름과 확장자를 분리한다', () => {
    expect(name('/tmp/a/b.txt')).toBe('b.txt');
    expect(name('C:\\temp\\b.zip')).toBe('b.zip');
    expect(stem('report.tar.gz')).toBe('report');
    expect(stem('FINAL.TAR.BZ2')).toBe('FINAL');
    expect(stem('photo.jpeg')).toBe('photo');
    expect(stem('.hidden')).toBe('.hidden');
    expect(stem('a.b.c')).toBe('a.b');
    expect(stem('README')).toBe('README');
});

test('바이트 크기를 단위와 함께 표시한다', () => {
    expect(bytes(0)).toBe('0 B');
    expect(bytes(1024)).toBe('1 KB');
    expect(bytes(1536)).toBe('1.5 KB');
    expect(bytes(1024 ** 3)).toBe('1 GB');
});
