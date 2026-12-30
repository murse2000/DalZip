import { invoke, isTauri } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

const themes = { dark: '다크', light: '라이트', system: '시스템 설정', contrast: '고대비' };
const sizes = { normal: '기본', large: '크게', larger: '더 크게' };
export type Preferences = {
    theme: keyof typeof themes;
    textSize: keyof typeof sizes;
    mainOpenFolder: boolean;
    compressOpenFolder: boolean;
    extractOpenFolder: boolean;
    compressAutoClose: boolean;
    extractAutoClose: boolean;
    showCompressOptions: boolean;
};

export const preferences: Preferences = {
    theme: 'dark', textSize: 'normal', mainOpenFolder: true,
    compressOpenFolder: true, compressAutoClose: false,
    extractOpenFolder: true, extractAutoClose: false, showCompressOptions: false,
};

type PreferenceKey = keyof Preferences;
let saved = Promise.resolve();
export const flushPreferences = () => saved;
let onChange: (previous: Preferences) => void = () => {};
const native = isTauri();
const systemLight = window.matchMedia?.('(prefers-color-scheme: light)');

function applyPalette() {
    const theme = preferences.theme;
    document.documentElement.dataset.palette = theme === 'system' ? (systemLight?.matches ? 'light' : 'dark') : theme;
}
systemLight?.addEventListener('change', applyPalette);

function apply(values: Preferences) {
    const previous = { ...preferences };
    Object.assign(preferences, values);
    const root = document.documentElement;
    root.dataset.theme = values.theme;
    root.dataset.textSize = values.textSize;
    applyPalette();
    syncControls();
    onChange(previous);
}

function syncControls() {
    document.querySelectorAll<HTMLInputElement | HTMLSelectElement>('[data-preference]').forEach(control => {
        const value = preferences[control.dataset.preference as PreferenceKey];
        if (control instanceof HTMLInputElement) control.checked = Boolean(value);
        else control.value = String(value);
    });
}

export async function initializePreferences(changed: typeof onChange, report: (message: string) => void) {
    onChange = changed;
    const legacyOpenFolder = localStorage.getItem('dalzip-open-after') !== 'false';
    if (native) {
        await listen<Preferences>('preferences-changed', event => apply(event.payload));
        try {
            apply(await invoke<Preferences>('get_preferences', { legacyOpenFolder }));
            localStorage.removeItem('dalzip-open-after');
        } catch (error) {
            apply({ ...preferences, mainOpenFolder: legacyOpenFolder });
            report(`설정을 읽지 못했습니다. ${error}`);
        }
    } else {
        apply({ ...preferences, mainOpenFolder: legacyOpenFolder });
    }
    document.addEventListener('change', event => {
        const control = event.target;
        if (!(control instanceof HTMLInputElement || control instanceof HTMLSelectElement)) return;
        const key = control.dataset.preference as PreferenceKey;
        if (!key) return;
        const value = control instanceof HTMLInputElement ? control.checked : control.value;
        if (!native) { apply({ ...preferences, [key]: value }); return; }
        saved = saved.then(() => invoke<void>('set_preference', { key, value })).catch(error => {
            syncControls();
            report(`설정을 저장하지 못했습니다. ${error}`);
        });
    });
}

function attrs(key: PreferenceKey) {
    const id = key.replace(/[A-Z]/g, letter => '-' + letter.toLowerCase());
    return `id="${id}" data-preference="${key}"`;
}

export function checkbox(key: PreferenceKey, id?: string) {
    const attributes = id ? `id="${id}" data-preference="${key}"` : attrs(key);
    return `<input type="checkbox" ${attributes} ${preferences[key] ? 'checked' : ''}>`;
}

function select(key: 'theme' | 'textSize', choices: Record<string, string>) {
    const options = Object.entries(choices).map(([value, label]) =>
        `<option value="${value}" ${preferences[key] === value ? 'selected' : ''}>${label}</option>`);
    return `<select ${attrs(key)}>${options.join('')}</select>`;
}

export function preferenceControls() {
    return `<div class="appearance">
        <label>테마 ${select('theme', themes)}</label>
        <label>글자 크기 ${select('textSize', sizes)}</label>
    </div>
    <section class="after-job" aria-labelledby="after-title">
        <h2 id="after-title">작업 완료 후</h2>
        <label class="option-toggle">${checkbox('mainOpenFolder')} 메인 창에서 압축 해제 후 결과 폴더 열기</label>
        ${(['compress', 'extract'] as const).map(kind => {
            const action = kind === 'compress' ? '우클릭 압축하기' : '우클릭 압축 풀기';
            return `<div role="group" aria-label="${action}"><span>${action}</span>
                <label class="option-toggle">${checkbox(`${kind}OpenFolder`)} 폴더 열기</label>
                <label class="option-toggle">${checkbox(`${kind}AutoClose`)} 3초 후 창 닫기</label>
            </div>`;
        }).join('')}
    </section>
    <label class="option-toggle" id="always-options">${checkbox('showCompressOptions')} 우클릭 압축 전에 항상 옵션 표시</label>
    <p class="muted small">한 번만 설정하려면 Shift를 누른 채 압축 메뉴를 선택하세요.</p>`;
}
