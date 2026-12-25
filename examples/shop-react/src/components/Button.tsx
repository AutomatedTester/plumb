import type { ComponentProps } from 'react'

const looks = {
  primary: 'bg-pine-900 px-5 py-2.5 font-semibold text-white hover:bg-pine-700',
  quiet: 'border border-pine-900/25 px-3 py-1.5 text-sm font-medium hover:border-pine-900 hover:bg-pine-50',
}

type ButtonProps = ComponentProps<'button'> & { look?: keyof typeof looks }

export function Button({ look = 'primary', type = 'button', className = '', ...props }: ButtonProps) {
  return (
    <button
      type={type}
      className={`cursor-pointer rounded-lg transition-colors disabled:cursor-default disabled:opacity-50 ${looks[look]} ${className}`}
      {...props}
    />
  )
}
