import 'reflect-metadata';
import { DataSource, type DataSourceOptions } from 'typeorm';
import { CreateReturns1767225600000 } from './migrations/1767225600000-create-returns.js';
import { ReturnItem } from './returns/entities/return-item.entity.js';
import { Return } from './returns/entities/return.entity.js';

export const options = (): DataSourceOptions => ({
  type: 'postgres',
  url: process.env.DATABASE_URL,
  entities: [Return, ReturnItem],
  migrations: [CreateReturns1767225600000],
});

/** For TypeORM's command line, which runs the migrations. */
export default new DataSource(options());
