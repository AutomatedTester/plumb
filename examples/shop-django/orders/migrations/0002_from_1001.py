from django.db import migrations


class Migration(migrations.Migration):
    dependencies = [("orders", "0001_initial")]
    operations = [
        migrations.RunSQL(
            "ALTER TABLE orders_order ALTER COLUMN number SET START WITH 1001 RESTART",
            migrations.RunSQL.noop,
        )
    ]
