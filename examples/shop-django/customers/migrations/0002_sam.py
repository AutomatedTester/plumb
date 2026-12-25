from django.db import migrations

CARDS = [("Visa", "4242", 12, 2030), ("Mastercard", "4444", 8, 2028), ("Visa", "0005", 11, 2025)]


def add_sam(apps, schema_editor):
    Customer = apps.get_model("customers", "Customer")
    Card = apps.get_model("customers", "Card")
    sam = Customer.objects.create(name="Sam Taylor", email="sam@example.com")
    for brand, last4, month, year in CARDS:
        Card.objects.create(customer=sam, brand=brand, last4=last4, expires_month=month, expires_year=year)


class Migration(migrations.Migration):
    dependencies = [("customers", "0001_initial")]
    operations = [migrations.RunPython(add_sam, migrations.RunPython.noop)]
