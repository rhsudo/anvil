import js from '@eslint/js';
import { defineConfig } from 'eslint/config';
import globals from 'globals';
import ts from 'typescript-eslint';

export default defineConfig(
	{ ignores: ['node_modules/'] },
	js.configs.recommended,
	ts.configs.recommendedTypeChecked,
	{
		languageOptions: {
			parserOptions: { projectService: true },
			globals: globals.browser
		},
		rules: {
			// TypeScript checks names itself (typescript-eslint's advice).
			'no-undef': 'off'
		}
	}
);
