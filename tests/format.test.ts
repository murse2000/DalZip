import { expect, test } from 'vitest';
import { bytes, e, eta, name, stem } from '../src/format';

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

test('남은 시간을 사람이 읽기 쉬운 형식으로 표시한다', () => {
    expect(eta(null)).toBe('');
    expect(eta(0.2)).toBe('1초 미만');
    expect(eta(1.2)).toBe('2초');
    expect(eta(60)).toBe('1분');
    expect(eta(125)).toBe('2분 5초');
    expect(eta(3600 + 120)).toBe('1시간 2분');
});
