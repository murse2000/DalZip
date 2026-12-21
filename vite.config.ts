import { defineConfig } from 'vite';
import { resolve } from 'node:path';

export default defineConfig({
    build: {
        rollupOptions: {
            input: {
                main: resolve('index.html'),
                extract: resolve('extract.html'),
                compress: resolve('compress.html'),
            },
        },
    },
});
