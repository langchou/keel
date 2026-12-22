import React, { useMemo } from 'react';
import { encodeQrCode, qrMatrixToSvgPath, type QrEccLevel } from '../lib/qrcode';

export interface QrCodeSvgProps {
  value: string;
  size?: number;
  ecc?: QrEccLevel;
  quietZone?: number;
  label?: string;
  className?: string;
}

/**
 * Crisp black-on-white monochrome SVG QR Code with ISO quiet zone.
 * Always renders pure #000000 modules on #FFFFFF background so mobile cameras scan reliably
 * regardless of light or dark desktop theme.
 */
export function QrCodeSvg({
  value,
  size = 148,
  ecc = 'M',
  quietZone = 4,
  label = '配对二维码',
  className,
}: QrCodeSvgProps) {
  const encoded = useMemo(() => {
    try {
      const matrix = encodeQrCode(value, ecc);
      return qrMatrixToSvgPath(matrix, quietZone);
    } catch {
      return null;
    }
  }, [value, ecc, quietZone]);

  if (!encoded) return null;

  return (
    <svg
      role="img"
      aria-label={label}
      width={size}
      height={size}
      viewBox={`0 0 ${encoded.viewBoxSize} ${encoded.viewBoxSize}`}
      shapeRendering="crispEdges"
      className={className}
      style={{ display: 'block', background: '#FFFFFF' }}
    >
      <rect width={encoded.viewBoxSize} height={encoded.viewBoxSize} fill="#FFFFFF" />
      <path d={encoded.pathD} fill="#000000" />
    </svg>
  );
}
