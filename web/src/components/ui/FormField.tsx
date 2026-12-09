import type { ComponentPropsWithRef } from 'react';

const autofillOptOut = {
  autoComplete: 'off',
  'data-1p-ignore': 'true',
  'data-lpignore': 'true',
  'data-bwignore': 'true',
  'data-form-type': 'other',
} as const;

export function FormInput({ type, className, ...props }: ComponentPropsWithRef<'input'>) {
  const masked = type === 'password' && globalThis.CSS?.supports('-webkit-text-security', 'disc');
  return (
    <input
      {...props}
      {...autofillOptOut}
      type={masked ? 'text' : type}
      autoComplete={type === 'password' && !masked ? 'new-password' : 'off'}
      className={masked ? [className, 'masked-input'].filter(Boolean).join(' ') : className}
      spellCheck={props.spellCheck ?? false}
      autoCapitalize={props.autoCapitalize ?? 'none'}
    />
  );
}

export function FormTextarea(props: ComponentPropsWithRef<'textarea'>) {
  return <textarea {...props} {...autofillOptOut} />;
}
