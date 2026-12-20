// 암호화된 압축 파일의 비밀번호를 묻는 대화상자입니다. 입력값은 저장하지 않습니다.
export function requestPassword(retry = false): Promise<string | null> {
    return new Promise(resolve => {
        const dialog = document.createElement('dialog');
        dialog.className = 'password-dialog';
        dialog.innerHTML = `<form method="dialog"><h2>${retry ? '암호가 올바르지 않습니다' : '암호화된 압축 파일입니다'}</h2><p>${retry ? '다시 입력해 주세요. 암호는 저장하지 않습니다.' : '암호는 저장하지 않습니다.'}</p><input type="password" name="password" placeholder="압축 파일 암호" autocomplete="off" autofocus aria-label="압축 파일 암호"><div><button type="button" class="button" data-password-cancel>취소</button><button type="submit" class="button primary">계속</button></div></form>`;
        document.body.append(dialog);
        dialog.showModal();
        const input = dialog.querySelector('input')!;
        let submitted: string | null = null;
        dialog.querySelector('[data-password-cancel]')!.addEventListener('click', () => dialog.close('cancel'));
        dialog.querySelector('form')!.addEventListener('submit', event => {
            event.preventDefault();
            submitted = input.value;
            dialog.close('ok');
        });
        dialog.addEventListener('close', () => {
            resolve(dialog.returnValue === 'ok' ? submitted : null);
            dialog.remove();
        }, { once: true });
    });
}
