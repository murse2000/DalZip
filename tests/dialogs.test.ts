// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test } from 'vitest';
import { requestPassword } from '../src/dialogs';

beforeEach(() => {
    document.body.replaceChildren();
    HTMLDialogElement.prototype.showModal = function () { this.open = true; };
    HTMLDialogElement.prototype.close = function (value?: string) {
        this.open = false;
        if (value !== undefined) this.returnValue = value;
        this.dispatchEvent(new Event('close'));
    };
});
afterEach(() => { document.body.replaceChildren(); });

test('Enter 제출로 입력한 암호를 반환하고 대화상자를 닫는다', async () => {
    const promise = requestPassword();
    const input = document.querySelector<HTMLInputElement>('dialog input')!;
    expect(document.querySelector('dialog h2')!.textContent).toContain('암호화된 압축 파일');
    input.value = '달베어-암호';
    document.querySelector('dialog form')!.dispatchEvent(new Event('submit', { cancelable: true, bubbles: true }));
    await expect(promise).resolves.toBe('달베어-암호');
    expect(document.querySelector('dialog')).toBeNull();
});

test('취소하면 null을 반환한다', async () => {
    const promise = requestPassword();
    document.querySelector<HTMLButtonElement>('[data-password-cancel]')!.click();
    await expect(promise).resolves.toBeNull();
    expect(document.querySelector('dialog')).toBeNull();
});

test('재시도 안내를 표시하고 ESC로 닫으면 null을 반환한다', async () => {
    const promise = requestPassword(true);
    expect(document.querySelector('dialog h2')!.textContent).toContain('암호가 올바르지 않습니다');
    expect(document.querySelector('dialog p')!.textContent).toContain('다시 입력');
    document.querySelector('dialog')!.dispatchEvent(new Event('close'));
    await expect(promise).resolves.toBeNull();
    expect(document.querySelector('dialog')).toBeNull();
});
