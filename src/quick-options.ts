import { invoke } from '@tauri-apps/api/core';
import { save } from '@tauri-apps/plugin-dialog';
import { createFormats, displayPath, outputForFormat, supportsPassword, type Compression } from './compression';
import { e, name } from './format';

export function suggest(sources: string[], format: string) {
    return invoke<string>('suggest_unique_output', { sources, format });
}

export function chooseCompression(root: HTMLElement, sources: string[], suggested: string, signal: AbortSignal) {
    const source = `${name(sources[0])}${sources.length > 1 ? ` 외 ${sources.length - 1}개` : ''}`;
    root.innerHTML = `<form id="quick-options">
        <div class="ex-title-row"><h1>압축 옵션</h1><span class="truncate" title="${e(source)}">${e(source)}</span></div>
        <div class="quick-pair">
            <label>형식<select id="quick-format">${createFormats.map(f => `<option value="${f}">${f.toUpperCase()}</option>`).join('')}</select></label>
            <label>압축 수준<select id="quick-level"><option value="0">저장만</option><option value="1">빠르게</option><option value="6" selected>표준</option><option value="9">최대 압축</option></select></label>
        </div>
        <div class="quick-pair" id="quick-protection">
            <label>암호<input type="password" autocomplete="new-password" id="quick-password" placeholder="선택 사항"></label>
            <label>암호 확인<input type="password" autocomplete="new-password" id="quick-confirm" placeholder="한 번 더 입력"></label>
        </div>
        <p id="no-password" hidden>이 형식은 암호를 지원하지 않습니다.</p>
        <label for="quick-output">저장 위치</label>
        <div class="quick-location"><input id="quick-output" readonly><button type="button" class="button" id="quick-browse">변경…</button></div>
        <p id="quick-error" role="alert"></p>
        <div class="ex-actions"><button type="button" id="quick-cancel" class="button">취소</button>
            <button type="submit" id="quick-start" class="button primary">압축하기</button></div>
    </form>`;
    const form = root.querySelector<HTMLFormElement>('#quick-options')!;
    const format = form.querySelector<HTMLSelectElement>('#quick-format')!;
    const level = form.querySelector<HTMLSelectElement>('#quick-level')!;
    const password = form.querySelector<HTMLInputElement>('#quick-password')!;
    const confirm = form.querySelector<HTMLInputElement>('#quick-confirm')!;
    const output = form.querySelector<HTMLInputElement>('#quick-output')!;
    const browse = form.querySelector<HTMLButtonElement>('#quick-browse')!;
    const start = form.querySelector<HTMLButtonElement>('#quick-start')!;
    const error = form.querySelector<HTMLElement>('#quick-error')!;
    let custom = false;
    function showOutput(path: string) {
        output.value = displayPath(path);
        output.title = output.value;
        output.classList.remove('clipped');
        output.classList.toggle('clipped', output.scrollWidth > output.clientWidth);
        output.scrollLeft = output.scrollWidth;
    }
    showOutput(suggested);
    format.onchange = async () => {
        const protectedFormat = supportsPassword(format.value);
        form.querySelector<HTMLElement>('#quick-protection')!.hidden = !protectedFormat;
        form.querySelector<HTMLElement>('#no-password')!.hidden = protectedFormat;
        level.options[0].disabled = !protectedFormat;
        if (!protectedFormat) {
            password.value = confirm.value = '';
            if (level.value === '0') level.value = '6';
        }
        error.textContent = '';
        if (custom) { showOutput(outputForFormat(output.value, format.value)); return; }
        start.disabled = browse.disabled = format.disabled = true;
        try {
            showOutput(await suggest(sources, format.value));
        } catch (err) {
            showOutput('');
            error.textContent = String(err);
        } finally {
            browse.disabled = format.disabled = false;
            start.disabled = !output.value;
        }
    };
    browse.onclick = async () => {
        start.disabled = browse.disabled = format.disabled = true;
        try {
            const selected = await save({
                title: '새 압축 파일 저장', defaultPath: output.value,
                filters: [{ name: format.value.toUpperCase(), extensions: [format.value.split('.').pop()!] }],
            });
            if (selected) {
                custom = true;
                // The Windows picker may append just ".gz" for a multi-part extension.
                const ext = '.' + format.value.split('.').pop();
                const lower = selected.toLowerCase();
                const partial = format.value.startsWith('tar.') && lower.endsWith(ext) && !lower.endsWith('.' + format.value);
                showOutput(outputForFormat(partial ? selected.slice(0, -ext.length) : selected, format.value));
                error.textContent = '';
            }
        } catch (err) {
            error.textContent = String(err);
        } finally {
            browse.disabled = format.disabled = false;
            start.disabled = !output.value;
        }
    };
    return new Promise<Compression | null>(resolve => {
        const cancel = () => finish(null);
        function finish(options: Compression | null) {
            signal.removeEventListener('abort', cancel);
            password.value = confirm.value = '';
            resolve(options);
        }
        form.onsubmit = event => {
            event.preventDefault();
            if (start.disabled) return;
            if (password.value !== confirm.value) {
                error.textContent = '두 암호가 일치하지 않습니다.';
                confirm.focus();
                return;
            }
            start.disabled = true;
            finish({ output: output.value, format: format.value, level: Number(level.value), password: password.value || null });
        };
        if (signal.aborted) { cancel(); return; }
        signal.addEventListener('abort', cancel, { once: true });
        form.querySelector<HTMLButtonElement>('#quick-cancel')!.onclick = cancel;
        form.onkeydown = event => { if (event.key === 'Escape') cancel(); };
        format.focus();
    });
}
