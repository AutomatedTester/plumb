import { Type } from 'class-transformer';
import { IsInt, IsOptional, IsPositive } from 'class-validator';

export class FindReturnsDto {
  @IsOptional()
  @Type(() => Number)
  @IsInt()
  @IsPositive()
  order?: number;
}
